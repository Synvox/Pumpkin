//! Hinterland scenes around a castle town: farms, hamlets, camps, ruins.
//!
//! Placement is a pure function of seed + cell through the same RNG stream
//! the planner already uses. Each scene is an axis-aligned rect of occupancy
//! cells; buildings are extra [`Lot`]s so the stamper and watertight check
//! reuse the existing house / church paths.

use crate::buildings::{BuildingKind, Lot};
use crate::cells::{CellKind, Occupancy};
use crate::geom::{
    Dir, Rect, bresenham, dist2, dist2_to_segment, near_poly_edge, point_in_poly,
    rect_chebyshev_gap,
};
use crate::height::{HeightGrid, MAX_LOT_RELIEF};
use crate::palette::PaletteKind;
use crate::rng::TownRng;
use crate::town::TownPos;

/// Extra blocks around every scene where feature trees and floating plants
/// are stripped. Occupancy Green/Harbor fill plus stamp clear.
pub const SCENE_YARD_MARGIN: i32 = 6;

/// Extra strip around a frontier yard so hanging Features trunks and leaf
/// strips cannot float over the curtain in the scene crop.
pub const FRONTIER_TREE_MARGIN: i32 = 10;

/// Keep feature trees this far from a roofed lot so trunks do not punch eaves.
pub const BUILDING_TREE_MARGIN: i32 = 4;

/// Occupancy keepout around the walled town (curtain, pomerium, fosse).
pub const TOWN_TREE_MARGIN: i32 = 8;
/// Extra stamp strip so hanging Features canopies cannot sit on the fosse.
pub const TREE_STRIP_MARGIN: i32 = 16;

/// Close-up iso pad around the war scenes (`inflate(8)` plus render pad 2).
pub(crate) const WAR_SCENE_CROP: i32 = 10;

/// Minimum gap between hinterland settlements and POIs (yards, not wall-to-wall).
const MIN_SETTLEMENT_GAP: i32 = 16;

/// Cog hull along the keel. Beam is 7 so the bow can taper to a point.
const COG_LEN: i32 = 19;
const COG_BEAM: i32 = 7;

/// Harbour shipyard stamp is kept but not placed.
const PLACE_SHIPYARD: bool = false;
const SLIP_HULL_LEN: i32 = 17;
const SLIP_HULL_BEAM: i32 = 5;

/// What a hinterland rect is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum SceneKind {
    Hamlet,
    Farmstead,
    Orchard,
    Pasture,
    Watchtower,
    Ruin,
    Monastery,
    PillagerCamp,
    Graveyard,
    Harbour,
    Plaza,
    Cathedral,
    MountainFortress,
    Mine,
    Tourney,
    /// Siege-scarred border town between Alder and Raven.
    Frontier,
    /// Riverside hamlet with a stone bridge, mills and docks.
    Riverside,
    /// Motte-and-bailey manor: raised keep, palisaded bailey, hall and stables.
    Manor,
    /// Walled abbey vineyard on a hillside.
    Vineyard,
    /// Cliffside or river-gorge town on stacked terraces.
    Gorge,
    /// Taiga stave church with dragon-head gables.
    StaveChurch,
    /// Desert caravanserai with a courtyard and minarets.
    Caravanserai,
    /// Inner-city market quarter around the civic square.
    MarketQuarter,
    /// Smithies, tanneries and workshops along a street.
    CraftsmenRow,
    /// Townhouses and gardens on the castle side of town.
    NobleQuarter,
    /// Warehouses and inns at the downhill / water gate.
    DocksQuarter,
    /// Logging camp with cottages and stacked timber.
    LumberCamp,
    /// Graveyard, cloister and bishop's house beside the cathedral.
    CathedralClose,
    /// Cottages, tannery and almshouse outside the main gate.
    Extramural,
    /// Collapsed cloister and nave between towns.
    RuinedAbbey,
    /// Palisade camp tucked in a carved ravine.
    BanditHideout,
    /// Palisaded war camp in woods or a ravine, distinct from the hideout.
    BanditWarCamp,
    /// Lone round tower on a crag.
    HermitTower,
    /// Ring of standing stones on a green.
    StoneCircle,
    /// Gallows at a hinterland road junction.
    Gallows,
    /// Broken curtain and keep stump on a rise.
    CastleRuin,
    /// Gatehouse and barred deck over a river.
    TollBridge,
    /// Charcoal-burners' hut and mounds in a woodland clearing.
    CharcoalCamp,
    /// Coaching inn with a stable, yard and hanging sign.
    RoadsideInn,
    /// Walled hinterland market with a guildhall and stalls.
    WalledMarket,
    /// Miller's hamlet with a race, wheel and granary.
    MillHamlet,
    /// Hilltop beacon or watch-fire along a hinterland road.
    Beacon,
    /// Open quarry with cranes, cut stone and a mason's lodge.
    Quarry,
    /// Palisaded siege camp outside a castle.
    SiegeCamp,
    /// Royal hunting lodge, deer park, kennels and stables.
    HuntingLodge,
    /// Harbour shipyard with a slipway cog, ropewalk and timber stacks.
    Shipyard,
    /// Town-square festival: maypole, market cross and pillory.
    Festival,
    /// Ridge mill with the sail disc in the close-up crop.
    RidgeMill,
    /// Wayside pilgrim chapel with a furnished nave.
    PilgrimChapel,
    /// Enemy palisaded war-camp: tower, cages, forge and siege yard.
    PillagerStronghold,
    /// Older, partly collapsed castle (128×128+), terrain-following.
    RuinedCastle,
    /// Hinterland walled city around a cathedral, market and guild halls.
    CathedralCity,
}

impl SceneKind {
    /// Short label for PNG titles.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Hamlet => "Hamlet",
            Self::Farmstead => "Farmstead",
            Self::Orchard => "Orchard",
            Self::Pasture => "Pasture",
            Self::Watchtower => "Watchtower",
            Self::Ruin => "Ruined village",
            Self::Monastery => "Monastery",
            Self::PillagerCamp => "Pillager camp",
            Self::Graveyard => "Graveyard",
            Self::Harbour => "Harbour",
            Self::Plaza => "Plaza",
            Self::Cathedral => "Cathedral",
            Self::MountainFortress => "Mountain fortress",
            Self::Mine => "Mine",
            Self::Tourney => "Jousting lists",
            Self::Frontier => "Frontier town",
            Self::Riverside => "Riverside town",
            Self::Manor => "Motte-and-bailey manor",
            Self::Vineyard => "Terraced vineyard village",
            Self::Gorge => "Gorge town",
            Self::StaveChurch => "Stave church",
            Self::Caravanserai => "Caravanserai",
            Self::MarketQuarter => "Market quarter",
            Self::CraftsmenRow => "Craftsmen's row",
            Self::NobleQuarter => "Noble quarter",
            Self::DocksQuarter => "Docks quarter",
            Self::LumberCamp => "Lumber camp",
            Self::CathedralClose => "Cathedral close",
            Self::Extramural => "Extramural suburb",
            Self::RuinedAbbey => "Ruined abbey",
            Self::BanditHideout => "Bandit hideout",
            Self::BanditWarCamp => "Bandit war camp",
            Self::HermitTower => "Hermit's tower",
            Self::StoneCircle => "Stone circle",
            Self::Gallows => "Crossroads gallows",
            Self::CastleRuin => "Castle ruin",
            Self::TollBridge => "Toll bridge",
            Self::CharcoalCamp => "Charcoal camp",
            Self::RoadsideInn => "Roadside inn",
            Self::WalledMarket => "Walled market",
            Self::MillHamlet => "Mill hamlet",
            Self::Beacon => "Hilltop beacon",
            Self::Quarry => "Quarry",
            Self::SiegeCamp => "Siege camp",
            Self::HuntingLodge => "Royal hunting lodge",
            Self::Shipyard => "Harbour shipyard",
            Self::Festival => "Town square festival",
            Self::RidgeMill => "Ridge windmill",
            Self::PilgrimChapel => "Pilgrim chapel",
            Self::PillagerStronghold => "Pillager stronghold",
            Self::RuinedCastle => "Ruined castle",
            Self::CathedralCity => "Cathedral city",
        }
    }
}

/// Extra strip around a scene so hanging Features canopies cannot float
/// in the close-up crop.
#[must_use]
pub const fn scene_tree_margin(kind: SceneKind) -> i32 {
    match kind {
        SceneKind::Frontier
        | SceneKind::CastleRuin
        | SceneKind::RuinedAbbey
        | SceneKind::RuinedCastle
        | SceneKind::PillagerStronghold => SCENE_YARD_MARGIN + FRONTIER_TREE_MARGIN,
        _ => SCENE_YARD_MARGIN,
    }
}

/// One placed scene. Geometry only; AI reads spawn points from [`crate::info::TownInfo`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Scene {
    pub kind: SceneKind,
    pub rect: Rect,
}

/// Paints hinterland occupancy and extra lots. Call after town lots and the
/// first farm ring, before water-use remapping.
pub fn place_scenes(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: Rect,
    town: Rect,
    origin: TownPos,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    palette: PaletteKind,
    walled_city: bool,
) -> Vec<Scene> {
    let mut scenes = Vec::new();
    let search = occ.bounds;
    let keep_out = castle.inflate(10);

    place_farmsteads(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        rng,
        &mut scenes,
    );
    place_orchard_and_pasture(occ, grid, search, town, keep_out, rng, &mut scenes);
    // Hero landmark: sit it before hamlets and camps fill the hinterland.
    place_cathedral_city(
        occ,
        grid,
        town,
        keep_out,
        search,
        lots,
        seed,
        palette,
        &mut scenes,
    );
    crate::fortress::place_mountain_fortress(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        &mut scenes,
    );
    place_hamlet(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        rng,
        palette,
        &mut scenes,
    );
    place_watchtower(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        rng,
        &mut scenes,
    );
    place_ruin(occ, grid, search, town, keep_out, rng, &mut scenes);
    place_monastery(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        rng,
        &mut scenes,
    );
    place_graveyard(occ, grid, town, lots, rng, &mut scenes);
    place_pillager_camp(
        occ,
        grid,
        castle,
        town,
        search,
        lots,
        seed,
        rng,
        &mut scenes,
    );
    place_ruined_castle(occ, grid, search, town, keep_out, lots, seed, &mut scenes);
    place_hero(
        occ,
        grid,
        castle,
        town,
        search,
        lots,
        seed,
        walled_city,
        palette,
        rng,
        &mut scenes,
    );
    place_mine(occ, grid, search, town, keep_out, rng, &mut scenes);
    place_tourney(occ, grid, castle, town, search, rng, &mut scenes);
    place_siege_camp(
        occ,
        grid,
        castle,
        town,
        search,
        lots,
        seed,
        rng,
        &mut scenes,
    );
    place_frontier(occ, grid, search, town, keep_out, origin, rng, &mut scenes);
    // Before riverside/outskirts lots occupy the only wet crossing.
    let mut toll_rng = TownRng::salted(seed, 0x7011, origin_salt(search));
    place_toll_bridge(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        &mut toll_rng,
        &mut scenes,
    );
    place_riverside(occ, grid, search, town, keep_out, lots, seed, &mut scenes);
    paint_monastery_switchback(occ, grid, town, &scenes);
    crate::fortress::paint_fortress_switchback(occ, grid, town, &scenes);
    place_manor(occ, grid, search, town, keep_out, lots, seed, &mut scenes);
    place_hunting_lodge(occ, grid, search, town, keep_out, lots, seed, &mut scenes);
    place_vineyard(occ, grid, search, town, keep_out, lots, seed, &mut scenes);
    place_stave_church_scene(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        palette,
        &mut scenes,
    );
    place_caravanserai(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        palette,
        &mut scenes,
    );
    place_gorge_town(occ, grid, search, town, keep_out, lots, seed, &mut scenes);
    place_outskirts(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        rng,
        &mut scenes,
    );
    // Before mills and wayside POIs so mill-sail and quarry-jib keepout can see it.
    place_pillager_stronghold(occ, grid, castle, town, search, lots, seed, &mut scenes);
    place_edge_mills(occ, grid, search, town, keep_out, lots, seed, rng, &scenes);
    paint_wind_sails(occ, lots);
    paint_forge_yards(occ, lots);
    let mut extra = TownRng::salted(seed, 21, 2);
    place_extra_orchards_and_pastures(occ, grid, search, town, keep_out, &mut extra, &mut scenes);
    place_ridge_mills(
        occ, grid, search, town, keep_out, lots, seed, &mut extra, &scenes,
    );
    place_lumber_camp(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        &mut extra,
        &mut scenes,
    );
    paint_wind_sails(occ, lots);
    place_ridge_mill_scene(grid, lots, &mut scenes);
    place_wayside_pois(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        &mut extra,
        &mut scenes,
    );
    protect_war_scenes(occ, &scenes, town, lots);
    evict_mill_disc_lots(occ, lots, &scenes);
    paint_wind_sails(occ, lots);
    scenes
}

pub(crate) fn evict_mill_disc_lots(occ: &mut Occupancy, lots: &mut Vec<Lot>, scenes: &[Scene]) {
    let clip: Vec<Lot> = lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Windmill)
        .filter(|lot| {
            let (cx, cz) = lot.rect.center();
            mill_crop_keepout(scenes, cx, cz)
        })
        .cloned()
        .collect();
    for mill in clip {
        clear_sail_disc(occ, mill.rect.center());
        evict_lots_from(occ, lots, mill.rect);
    }
    let mills: Vec<Lot> = lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Windmill)
        .cloned()
        .collect();
    if mills.is_empty() {
        return;
    }
    let hits: Vec<Rect> = lots
        .iter()
        .filter(|lot| {
            lot.kind != BuildingKind::Windmill
                && lot.kind != BuildingKind::Watchtower
                && rect_hits_mill_sail(&mills, lot.rect)
        })
        .map(|lot| lot.rect)
        .collect();
    for rect in hits {
        evict_lots_from(occ, lots, rect);
    }
}

fn clear_sail_disc(occ: &mut Occupancy, (cx, cz): (i32, i32)) {
    for dz in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
        for dx in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
            if !mill_sail_covers(dx, dz) {
                continue;
            }
            let x = cx + dx;
            let z = cz + dz;
            if occ.kind(x, z) == CellKind::WindSail {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
}

fn evict_mills_hitting_rect(occ: &mut Occupancy, lots: &mut Vec<Lot>, rect: Rect) {
    let clip: Vec<Lot> = lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Windmill)
        .filter(|lot| {
            let (cx, cz) = lot.rect.center();
            mill_disc_hits_rect(cx, cz, rect)
        })
        .cloned()
        .collect();
    for mill in clip {
        clear_sail_disc(occ, mill.rect.center());
        evict_lots_from(occ, lots, mill.rect);
    }
}

/// Vineyard terraces and leftover crop fills must not eat the stronghold or
/// the ruined castle courtyard. Restore grass over those crop cells, then
/// stamp the war-scene occupancy again so a restripe cannot wipe the curtain.
fn protect_war_scenes(occ: &mut Occupancy, scenes: &[Scene], town: Rect, lots: &[Lot]) {
    for scene in scenes {
        if !matches!(
            scene.kind,
            SceneKind::RuinedCastle | SceneKind::PillagerStronghold
        ) {
            continue;
        }
        for z in scene.rect.min_z..=scene.rect.max_z {
            for x in scene.rect.min_x..=scene.rect.max_x {
                if matches!(
                    occ.kind(x, z),
                    CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Orchard
                        | CellKind::Pasture
                        | CellKind::Vine
                        | CellKind::Retaining
                        | CellKind::Hedge
                        | CellKind::FieldWall
                ) {
                    occ.set(x, z, CellKind::Green, true);
                }
            }
        }
        match scene.kind {
            SceneKind::RuinedCastle => {
                paint_ruined_castle_occupancy(occ, &ruined_castle_layout(scene.rect));
            }
            SceneKind::PillagerStronghold => {
                paint_stronghold_occupancy(occ, &pillager_stronghold_layout(scene.rect, town));
            }
            _ => {}
        }
        for lot in lots {
            if !scene.rect.intersects(lot.rect) {
                continue;
            }
            occ.fill_building(lot.rect, lot.id, true);
            if !matches!(
                lot.kind,
                BuildingKind::Watchtower
                    | BuildingKind::Outpost
                    | BuildingKind::BellTower
                    | BuildingKind::Windmill
                    | BuildingKind::Watermill
                    | BuildingKind::Stall
            ) {
                paint_eaves(occ, lot.rect);
            }
        }
    }
}

fn place_wayside_pois(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    place_ruined_abbey(occ, grid, search, town, keep_out, rng, scenes);
    place_castle_ruin(occ, grid, search, town, keep_out, rng, scenes);
    place_bandit_hideout(occ, grid, search, town, keep_out, rng, scenes);
    place_coaching_inn_scene(occ, grid, search, town, keep_out, lots, seed, rng, scenes);
    // Own salt so the chapel search does not shuffle later mill/harbour sites.
    let mut chapel_rng = TownRng::salted(seed, 35, 1);
    place_pilgrim_chapel(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        seed,
        &mut chapel_rng,
        scenes,
    );
    place_toll_bridge(occ, grid, search, town, keep_out, lots, seed, rng, scenes);
    place_charcoal_camp(occ, grid, search, town, keep_out, lots, seed, rng, scenes);
    place_walled_market(occ, grid, search, town, keep_out, lots, seed, rng, scenes);
    place_mill_hamlet(occ, grid, search, town, keep_out, lots, seed, rng, scenes);
    place_quarry(occ, grid, search, town, keep_out, lots, seed, rng, scenes);
    place_hermit_tower(occ, grid, search, town, keep_out, rng, scenes);
    place_stone_circle(occ, grid, search, town, keep_out, rng, scenes);
    place_crossroads_gallows(occ, grid, search, town, keep_out, rng, scenes);
    place_beacon_chain(occ, grid, search, town, keep_out, rng, scenes);
    // Own salt so the camp search does not shuffle mill/harbour/inn sites.
    let mut war_rng = TownRng::salted(seed, 40, 1);
    place_bandit_war_camp(
        occ,
        grid,
        search,
        town,
        keep_out,
        lots,
        &mut war_rng,
        scenes,
    );
}

fn place_ruined_abbey(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_site(occ, grid, search, town, keep_out, 32, 26, true, rng)
        .or_else(|| find_site(occ, grid, search, town, keep_out, 28, 22, true, rng))
    else {
        return;
    };
    occ.fill(yard, CellKind::Green, true);
    let nave = Rect::new(
        yard.min_x + 4,
        yard.min_z + 5,
        yard.max_x - 9,
        yard.min_z + 16,
    );
    stroke_rect_edges(occ, nave, CellKind::Ruin);
    for x in nave.min_x + 3..=nave.max_x - 3 {
        if x % 4 == 0 {
            occ.set(x, nave.min_z + 3, CellKind::Ruin, true);
            occ.set(x, nave.max_z - 3, CellKind::Ruin, true);
        }
    }
    let stump = Rect::new(
        nave.max_x + 2,
        nave.min_z,
        (nave.max_x + 6).min(yard.max_x - 1),
        nave.min_z + 4,
    );
    stroke_rect_edges(occ, stump, CellKind::Ruin);
    occ.set(stump.center().0, stump.center().1, CellKind::Green, true);
    let cloister = Rect::new(
        nave.min_x + 2,
        nave.max_z + 2,
        nave.max_x - 2,
        (nave.max_z + 8).min(yard.max_z - 2),
    );
    for x in (cloister.min_x..=cloister.max_x).step_by(3) {
        occ.set(x, cloister.min_z, CellKind::Arcade, true);
        occ.set(x, cloister.max_z, CellKind::Arcade, true);
    }
    for z in (cloister.min_z..=cloister.max_z).step_by(3) {
        occ.set(cloister.min_x, z, CellKind::Arcade, true);
        occ.set(cloister.max_x, z, CellKind::Arcade, true);
    }
    let graves = Rect::new(nave.min_x, yard.min_z + 1, nave.max_x, nave.min_z - 2);
    for x in graves.min_x..=graves.max_x {
        for z in graves.min_z..=graves.max_z {
            if (x + z) % 2 == 0 {
                occ.set(x, z, CellKind::Grave, true);
            }
        }
    }
    occ.set(graves.min_x, graves.center().1, CellKind::Lychgate, true);
    scenes.push(Scene {
        kind: SceneKind::RuinedAbbey,
        rect: yard,
    });
}

fn stroke_rect_edges(occ: &mut Occupancy, rect: Rect, kind: CellKind) {
    for x in rect.min_x..=rect.max_x {
        occ.set(x, rect.min_z, kind, true);
        occ.set(x, rect.max_z, kind, true);
    }
    for z in rect.min_z..=rect.max_z {
        occ.set(rect.min_x, z, kind, true);
        occ.set(rect.max_x, z, kind, true);
    }
}

fn place_castle_ruin(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_peak_site(occ, grid, search, town, keep_out, 22, 18, 2, rng)
        .or_else(|| find_site(occ, grid, search, town, keep_out, 22, 18, true, rng))
        .or_else(|| find_site(occ, grid, search, town, keep_out, 18, 16, true, rng))
    else {
        return;
    };
    occ.fill(yard, CellKind::Green, true);
    let curtain = yard.deflate(1);
    stroke_rect_edges(occ, curtain, CellKind::Ruin);
    let (cx, cz) = curtain.center();
    for x in cx - 1..=cx + 1 {
        occ.set(x, curtain.max_z, CellKind::Green, true);
    }
    let keep = Rect::new(cx - 3, cz - 3, cx + 3, cz + 3);
    stroke_rect_edges(occ, keep, CellKind::Ruin);
    occ.fill(keep.deflate(1), CellKind::Green, true);
    let towers = [
        Rect::new(
            curtain.min_x,
            curtain.min_z,
            curtain.min_x + 2,
            curtain.min_z + 2,
        ),
        Rect::new(
            curtain.max_x - 2,
            curtain.min_z,
            curtain.max_x,
            curtain.min_z + 2,
        ),
        Rect::new(
            curtain.min_x,
            curtain.max_z - 2,
            curtain.min_x + 2,
            curtain.max_z,
        ),
    ];
    for tower in towers {
        stroke_rect_edges(occ, tower, CellKind::Ruin);
    }
    for x in curtain.min_x + 2..=curtain.max_x - 2 {
        if x % 5 == 0 {
            occ.set(x, curtain.min_z - 1, CellKind::SiegeTrench, true);
        }
    }
    scenes.push(Scene {
        kind: SceneKind::CastleRuin,
        rect: yard,
    });
}

fn place_bandit_hideout(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_inland_site(
        occ,
        grid,
        search,
        town,
        keep_out.inflate(6),
        36,
        28,
        false,
        rng,
    )
    .or_else(|| {
        find_inland_site(
            occ,
            grid,
            search,
            town,
            keep_out.inflate(6),
            32,
            24,
            false,
            rng,
        )
    })
    .or_else(|| {
        find_inland_site(
            occ,
            grid,
            search,
            town,
            keep_out.inflate(6),
            28,
            22,
            false,
            rng,
        )
    }) else {
        return;
    };
    occ.fill(yard, CellKind::Green, true);
    let cz = yard.center().1;
    let ravine_x = yard.max_x - 2;
    for z in (yard.min_z + 1)..yard.max_z {
        for x in ravine_x - 1..=ravine_x + 1 {
            if yard.contains(x, z) {
                occ.set(x, z, CellKind::SiegeTrench, true);
            }
        }
    }
    let camp = Rect::new(
        yard.min_x + 2,
        yard.min_z + 2,
        (ravine_x - 4).max(yard.min_x + 14),
        yard.max_z - 2,
    );
    paint_staked_palisade(occ, camp);
    occ.set(camp.max_x, cz, CellKind::PalisadeGate, true);
    occ.set(camp.max_x, cz - 1, CellKind::Green, true);
    occ.set(camp.max_x, cz + 1, CellKind::Green, true);
    let (cx, czc) = camp.center();
    let fire = Rect::new(cx - 2, czc - 2, cx + 2, czc + 2);
    occ.fill(fire, CellKind::CampCourt, true);
    for x in cx..=camp.max_x {
        if occ.kind(x, czc) == CellKind::Green {
            occ.set(x, czc, CellKind::CampCourt, true);
        }
    }
    let look = Rect::new(camp.min_x + 3, czc - 1, camp.min_x + 5, czc + 1);
    if camp.contains(look.min_x, look.min_z) && camp.contains(look.max_x, look.max_z) {
        occ.fill(look, CellKind::WatchPost, true);
    }
    let tents = [
        Rect::new(
            camp.min_x + 3,
            camp.min_z + 3,
            camp.min_x + 5,
            camp.min_z + 5,
        ),
        Rect::new(
            camp.max_x - 6,
            camp.min_z + 3,
            camp.max_x - 4,
            camp.min_z + 5,
        ),
        Rect::new(
            camp.min_x + 3,
            camp.max_z - 5,
            camp.min_x + 5,
            camp.max_z - 3,
        ),
        Rect::new(
            camp.max_x - 6,
            camp.max_z - 5,
            camp.max_x - 4,
            camp.max_z - 3,
        ),
    ];
    for (i, tent) in tents.iter().enumerate() {
        if !camp.contains(tent.min_x, tent.min_z) || !camp.contains(tent.max_x, tent.max_z) {
            continue;
        }
        occ.fill(
            *tent,
            if i == 1 {
                CellKind::WarTent
            } else {
                CellKind::Tent
            },
            true,
        );
    }
    let loot = Rect::new(camp.max_x - 4, czc - 1, camp.max_x - 3, czc);
    if camp.contains(loot.min_x, loot.min_z) {
        occ.fill(loot, CellKind::LootPile, true);
    }
    occ.set(camp.min_x + 3, camp.max_z - 7, CellKind::Cage, true);
    occ.set(camp.min_x + 4, camp.max_z - 7, CellKind::Cage, true);
    let look2 = Rect::new(cx - 1, camp.min_z + 3, cx + 1, camp.min_z + 5);
    if camp.contains(look2.min_x, look2.min_z)
        && camp.contains(look2.max_x, look2.max_z)
        && !look2.intersects(fire)
        && !look2.intersects(look)
    {
        occ.fill(look2, CellKind::WatchPost, true);
    }
    let loot2 = Rect::new(
        camp.min_x + 7,
        camp.max_z - 8,
        camp.min_x + 8,
        camp.max_z - 7,
    );
    if camp.contains(loot2.min_x, loot2.min_z) {
        occ.fill(loot2, CellKind::LootPile, true);
    }
    let wagon = Rect::new(camp.max_x - 5, czc + 2, camp.max_x - 3, czc + 3);
    if camp.contains(wagon.min_x, wagon.min_z) && camp.contains(wagon.max_x, wagon.max_z) {
        let free = (wagon.min_x..=wagon.max_x)
            .all(|wx| (wagon.min_z..=wagon.max_z).all(|wz| occ.kind(wx, wz) == CellKind::Green));
        if free {
            occ.fill(wagon, CellKind::Wagon, true);
        }
    }
    scenes.push(Scene {
        kind: SceneKind::BanditHideout,
        rect: yard,
    });
}

fn place_bandit_war_camp(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &[Lot],
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    if scenes
        .iter()
        .any(|scene| scene.kind == SceneKind::BanditWarCamp)
    {
        return;
    }
    let mut blocked = keep_out.inflate(8);
    let mut yard = None;
    for &(w, d) in &[(48, 40), (44, 36), (40, 32), (36, 28)] {
        for _ in 0..8 {
            let candidate = find_inland_site(occ, grid, search, town, blocked, w, d, false, rng)
                .or_else(|| find_site(occ, grid, search, town, blocked, w, d, false, rng));
            let Some(candidate) = candidate else {
                break;
            };
            if landmark_blocked(scenes, candidate.inflate(MIN_SETTLEMENT_GAP))
                || near_settlement(occ, candidate, MIN_SETTLEMENT_GAP)
                || windmill_hits(lots, candidate)
            {
                blocked = union_scene_rect(blocked, candidate.inflate(4));
                continue;
            }
            yard = Some(candidate);
            break;
        }
        if yard.is_some() {
            break;
        }
    }
    let Some(yard) = yard else {
        return;
    };
    occ.fill(yard, CellKind::Green, true);
    let gate_dir = facing_town(yard, town);
    let far = gate_dir.opposite();
    // Shallow ravine on the far side so the camp sits in woods or a cut.
    match far {
        Dir::East => {
            for z in yard.min_z + 2..yard.max_z - 1 {
                for x in (yard.max_x - 2)..yard.max_x {
                    occ.set(x, z, CellKind::SiegeTrench, true);
                }
            }
        }
        Dir::West => {
            for z in yard.min_z + 2..yard.max_z - 1 {
                for x in yard.min_x + 1..=yard.min_x + 2 {
                    occ.set(x, z, CellKind::SiegeTrench, true);
                }
            }
        }
        Dir::South => {
            for x in yard.min_x + 2..yard.max_x - 1 {
                for z in (yard.max_z - 2)..yard.max_z {
                    occ.set(x, z, CellKind::SiegeTrench, true);
                }
            }
        }
        Dir::North => {
            for x in yard.min_x + 2..yard.max_x - 1 {
                for z in yard.min_z + 1..=yard.min_z + 2 {
                    occ.set(x, z, CellKind::SiegeTrench, true);
                }
            }
        }
    }
    let camp = Rect::new(
        yard.min_x + 4,
        yard.min_z + 4,
        yard.max_x - 4,
        yard.max_z - 4,
    );
    paint_staked_palisade(occ, camp);
    for z in camp.min_z..=camp.max_z {
        for x in camp.min_x..=camp.max_x {
            if camp.on_edge(x, z) && occ.kind(x, z) == CellKind::Green {
                occ.set(x, z, CellKind::Palisade, true);
            }
        }
    }
    paint_palisade_gate(occ, camp, gate_dir);
    let (cx, cz) = camp.center();
    let fire = Rect::new(cx - 2, cz - 2, cx + 2, cz + 2);
    occ.fill(fire, CellKind::CampCourt, true);
    let platform = war_camp_platform(grid, camp, fire);
    if camp.contains(platform.min_x, platform.min_z)
        && camp.contains(platform.max_x, platform.max_z)
        && !platform.intersects(fire)
    {
        occ.fill(platform, CellKind::WatchPost, true);
    }
    paint_lookout_firing_step(occ, camp, platform);
    let tents = war_camp_tents(camp, gate_dir, fire, platform);
    for (i, tent) in tents.iter().enumerate() {
        if !camp.contains(tent.min_x, tent.min_z) || !camp.contains(tent.max_x, tent.max_z) {
            continue;
        }
        if tent.intersects(fire) || tent.intersects(platform) {
            continue;
        }
        if !rect_all_kind(occ, *tent, CellKind::Green) {
            continue;
        }
        occ.fill(
            *tent,
            if i == 0 {
                CellKind::WarTent
            } else {
                CellKind::Tent
            },
            true,
        );
    }
    let (gx, gz) = palisade_gate_center(camp, gate_dir);
    let wagon = match gate_dir {
        Dir::North => Rect::new(gx - 1, gz + 2, gx + 2, gz + 4),
        Dir::South => Rect::new(gx - 1, gz - 4, gx + 2, gz - 2),
        Dir::East => Rect::new(gx - 4, gz - 1, gx - 2, gz + 2),
        Dir::West => Rect::new(gx + 2, gz - 1, gx + 4, gz + 2),
    };
    try_fill_green(occ, camp, wagon, CellKind::Wagon);
    let loot = match gate_dir {
        Dir::North => Rect::new(gx + 3, gz + 2, gx + 5, gz + 4),
        Dir::South => Rect::new(gx + 3, gz - 4, gx + 5, gz - 2),
        Dir::East => Rect::new(gx - 4, gz + 3, gx - 2, gz + 5),
        Dir::West => Rect::new(gx + 2, gz + 3, gx + 4, gz + 5),
    };
    try_fill_green(occ, camp, loot, CellKind::LootPile);
    let racks = match gate_dir {
        Dir::North | Dir::South => Rect::new(camp.min_x + 8, cz - 1, camp.min_x + 8, cz + 2),
        Dir::East | Dir::West => Rect::new(cx - 1, camp.min_z + 8, cx + 2, camp.min_z + 8),
    };
    try_fill_green(occ, camp, racks, CellKind::Pillory);
    let hides = match gate_dir {
        Dir::North | Dir::South => Rect::new(camp.max_x - 8, cz - 1, camp.max_x - 8, cz + 3),
        Dir::East | Dir::West => Rect::new(cx - 1, camp.max_z - 8, cx + 3, camp.max_z - 8),
    };
    try_fill_green(occ, camp, hides, CellKind::Gallows);
    let butcher = Rect::new(cx - 5, cz - 1, cx - 4, cz);
    try_fill_green(occ, camp, butcher, CellKind::Shrine);
    try_fill_green(
        occ,
        camp,
        Rect::new(cx + 4, cz - 5, cx + 4, cz - 5),
        CellKind::CampCourt,
    );
    try_fill_green(
        occ,
        camp,
        Rect::new(cx - 5, cz + 4, cx - 5, cz + 4),
        CellKind::CampCourt,
    );
    paint_forest_track(occ, yard, camp, gate_dir);
    scenes.push(Scene {
        kind: SceneKind::BanditWarCamp,
        rect: yard,
    });
}

fn war_camp_platform(grid: &HeightGrid, camp: Rect, fire: Rect) -> Rect {
    let pads = [
        Rect::new(
            camp.min_x + 3,
            camp.min_z + 3,
            camp.min_x + 7,
            camp.min_z + 7,
        ),
        Rect::new(
            camp.max_x - 7,
            camp.min_z + 3,
            camp.max_x - 3,
            camp.min_z + 7,
        ),
        Rect::new(
            camp.min_x + 3,
            camp.max_z - 7,
            camp.min_x + 7,
            camp.max_z - 3,
        ),
        Rect::new(
            camp.max_x - 7,
            camp.max_z - 7,
            camp.max_x - 3,
            camp.max_z - 3,
        ),
    ];
    pads.into_iter()
        .filter(|pad| !pad.intersects(fire))
        .max_by_key(|pad| grid.mean(pad.min_x, pad.min_z, pad.max_x, pad.max_z))
        .unwrap_or(pads[0])
}

fn war_camp_tents(camp: Rect, gate: Dir, fire: Rect, platform: Rect) -> Vec<Rect> {
    // Two side lanes plus a pair at the back wall, open court in the middle.
    let (left_x, right_x, start_z, along_z) = match gate {
        Dir::North | Dir::South => (camp.min_x + 3, camp.max_x - 6, camp.min_z + 4, true),
        Dir::East | Dir::West => (camp.min_z + 3, camp.max_z - 6, camp.min_x + 4, false),
    };
    let mut tents = Vec::with_capacity(8);
    for lane in 0..2 {
        let edge = if lane == 0 { left_x } else { right_x };
        for col in 0..3 {
            let along = start_z + col * 8;
            let mut tent = if along_z {
                Rect::new(edge, along, edge + 3, along + 3)
            } else {
                Rect::new(along, edge, along + 3, edge + 3)
            };
            if tent.intersects(fire) || tent.intersects(platform) {
                let along = along + 4;
                tent = if along_z {
                    Rect::new(edge, along, edge + 3, along + 3)
                } else {
                    Rect::new(along, edge, along + 3, edge + 3)
                };
            }
            tents.push(tent);
        }
    }
    let back = match gate {
        Dir::North => [
            Rect::new(
                camp.min_x + 10,
                camp.max_z - 6,
                camp.min_x + 13,
                camp.max_z - 3,
            ),
            Rect::new(
                camp.max_x - 13,
                camp.max_z - 6,
                camp.max_x - 10,
                camp.max_z - 3,
            ),
        ],
        Dir::South => [
            Rect::new(
                camp.min_x + 10,
                camp.min_z + 3,
                camp.min_x + 13,
                camp.min_z + 6,
            ),
            Rect::new(
                camp.max_x - 13,
                camp.min_z + 3,
                camp.max_x - 10,
                camp.min_z + 6,
            ),
        ],
        Dir::West => [
            Rect::new(
                camp.max_x - 6,
                camp.min_z + 10,
                camp.max_x - 3,
                camp.min_z + 13,
            ),
            Rect::new(
                camp.max_x - 6,
                camp.max_z - 13,
                camp.max_x - 3,
                camp.max_z - 10,
            ),
        ],
        Dir::East => [
            Rect::new(
                camp.min_x + 3,
                camp.min_z + 10,
                camp.min_x + 6,
                camp.min_z + 13,
            ),
            Rect::new(
                camp.min_x + 3,
                camp.max_z - 13,
                camp.min_x + 6,
                camp.max_z - 10,
            ),
        ],
    };
    tents.extend(back);
    tents
}

fn paint_lookout_firing_step(occ: &mut Occupancy, camp: Rect, platform: Rect) {
    let inner = camp.deflate(1);
    let near = platform.inflate(3);
    for z in inner.min_z..=inner.max_z {
        for x in inner.min_x..=inner.max_x {
            if inner.on_edge(x, z) && near.contains(x, z) && occ.kind(x, z) == CellKind::Green {
                occ.set(x, z, CellKind::PalisadeWalk, true);
            }
        }
    }
}

fn rect_all_kind(occ: &Occupancy, rect: Rect, kind: CellKind) -> bool {
    (rect.min_z..=rect.max_z).all(|z| (rect.min_x..=rect.max_x).all(|x| occ.kind(x, z) == kind))
}

fn try_fill_green(occ: &mut Occupancy, camp: Rect, rect: Rect, kind: CellKind) {
    if !camp.contains(rect.min_x, rect.min_z) || !camp.contains(rect.max_x, rect.max_z) {
        return;
    }
    if !rect_all_kind(occ, rect, CellKind::Green) {
        return;
    }
    occ.fill(rect, kind, true);
}

fn palisade_gate_center(camp: Rect, face: Dir) -> (i32, i32) {
    let (cx, cz) = camp.center();
    match face {
        Dir::North => (cx, camp.min_z),
        Dir::South => (cx, camp.max_z),
        Dir::East => (camp.max_x, cz),
        Dir::West => (camp.min_x, cz),
    }
}

fn paint_forest_track(occ: &mut Occupancy, yard: Rect, camp: Rect, gate: Dir) {
    let (mut x, mut z) = palisade_gate_center(camp, gate);
    let step = (gate.dx(), gate.dz());
    for _ in 0..48 {
        x += step.0;
        z += step.1;
        if !yard.contains(x, z) {
            break;
        }
        if matches!(
            occ.kind(x, z),
            CellKind::Green | CellKind::Empty | CellKind::PalisadeGate
        ) {
            occ.set(x, z, CellKind::Road, true);
        }
        let side = (gate.dz(), -gate.dx());
        for sign in [1, -1] {
            let sx = x + side.0 * sign;
            let sz = z + side.1 * sign;
            if yard.contains(sx, sz) && occ.kind(sx, sz) == CellKind::Green {
                occ.set(sx, sz, CellKind::Road, true);
            }
        }
    }
}

fn place_coaching_inn_scene(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut blocked = keep_out.inflate(8);
    let mut yard = None;
    for &(w, d) in &[(36, 30), (34, 30), (32, 30), (30, 28)] {
        for _ in 0..6 {
            let candidate = find_inland_site_near_road(occ, grid, search, town, blocked, w, d, rng)
                .or_else(|| find_inland_site(occ, grid, search, town, blocked, w, d, true, rng));
            let Some(candidate) = candidate else {
                break;
            };
            if landmark_blocked(scenes, candidate)
                || windmill_hits(lots, candidate)
                || scenes.iter().any(|scene| {
                    scene.kind == SceneKind::MountainFortress
                        && scene.rect.inflate(MIN_SETTLEMENT_GAP).intersects(candidate)
                })
            {
                blocked = union_scene_rect(blocked, candidate.inflate(2));
                continue;
            }
            yard = Some(candidate);
            break;
        }
        if yard.is_some() {
            break;
        }
    }
    let Some(yard) = yard else {
        return;
    };
    let (tw, td) = BuildingKind::Tavern.size();
    let (bw, bd) = BuildingKind::Barn.size();
    let tavern = Rect::new(
        yard.min_x + 2,
        yard.min_z + 2,
        yard.min_x + 1 + tw,
        yard.min_z + 1 + td,
    );
    let barn = Rect::new(
        yard.min_x + 2,
        yard.max_z - bd - 1,
        yard.min_x + 1 + bw,
        yard.max_z - 2,
    );
    if !grid.rect_is_poi_buildable(tavern)
        || !grid.rect_is_poi_buildable(barn)
        || barn.min_z <= tavern.max_z + 5
    {
        return;
    }
    occ.fill(yard, CellKind::Green, true);
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Tavern,
        tavern,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    let _ = force_lot(occ, grid, lots, seed, BuildingKind::Barn, barn, Dir::North);
    for z in tavern.max_z + 1..barn.min_z {
        for x in yard.min_x + 2..=yard.max_x - 2 {
            if matches!(occ.kind(x, z), CellKind::Green | CellKind::Eave) {
                occ.set(x, z, CellKind::Plaza, true);
            }
        }
    }
    paint_eaves(occ, tavern);
    paint_eaves(occ, barn);
    let (cx, cz) = (
        (tavern.min_x + barn.max_x) / 2,
        tavern.max_z + ((barn.min_z - tavern.max_z) / 2).max(2),
    );
    let well = Rect::new(cx - 1, cz - 1, cx + 1, cz + 1);
    if yard.contains(well.min_x, well.min_z) && yard.contains(well.max_x, well.max_z) {
        let free = (well.min_x..=well.max_x).all(|wx| {
            (well.min_z..=well.max_z)
                .all(|wz| matches!(occ.kind(wx, wz), CellKind::Plaza | CellKind::Green))
        });
        if free {
            occ.fill(well, CellKind::Well, true);
        }
    }
    let wagon = Rect::new(yard.max_x - 6, cz - 1, yard.max_x - 4, cz);
    if yard.contains(wagon.min_x, wagon.min_z) && yard.contains(wagon.max_x, wagon.max_z) {
        let free = (wagon.min_x..=wagon.max_x).all(|wx| {
            (wagon.min_z..=wagon.max_z)
                .all(|wz| matches!(occ.kind(wx, wz), CellKind::Plaza | CellKind::Green))
        });
        if free {
            occ.fill(wagon, CellKind::Wagon, true);
        }
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if yard.on_edge(x, z) && occ.kind(x, z) == CellKind::Green {
                occ.set(x, z, CellKind::Hedge, true);
            }
        }
    }
    scenes.push(Scene {
        kind: SceneKind::RoadsideInn,
        rect: yard,
    });
}

fn place_pilgrim_chapel(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) =
        find_inland_site_near_road(occ, grid, search, town, keep_out.inflate(8), 22, 16, rng)
            .or_else(|| {
                find_inland_site_near_road(
                    occ,
                    grid,
                    search,
                    town,
                    keep_out.inflate(8),
                    20,
                    14,
                    rng,
                )
            })
            .or_else(|| {
                find_inland_site(
                    occ,
                    grid,
                    search,
                    town,
                    keep_out.inflate(8),
                    18,
                    14,
                    true,
                    rng,
                )
            })
    else {
        return;
    };
    if landmark_blocked(scenes, yard) || windmill_hits(lots, yard) {
        return;
    }
    let (w, d) = BuildingKind::Chapel.size();
    let nave = Rect::new(
        yard.min_x + 2,
        yard.min_z + 2,
        yard.min_x + 1 + w,
        yard.min_z + 1 + d,
    );
    if !grid.rect_is_poi_buildable(nave) {
        return;
    }
    occ.fill(yard, CellKind::Green, true);
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Chapel,
        nave,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    paint_eaves(occ, nave);
    let graves = Rect::new(
        (nave.max_x + 2).min(yard.max_x - 4),
        yard.min_z + 3,
        yard.max_x - 1,
        (nave.max_z).min(yard.max_z - 2),
    );
    if graves.width() >= 3 && graves.depth() >= 3 && !graves.intersects(nave) {
        occ.fill(graves, CellKind::Grave, true);
        let lych = Rect::new(
            graves.min_x,
            graves.min_z,
            graves.min_x + 2,
            graves.min_z + 1,
        );
        if graves.contains(lych.max_x, lych.max_z) {
            occ.fill(lych, CellKind::Lychgate, true);
        }
        for gz in graves.min_z..=graves.max_z {
            for gx in graves.min_x..=graves.max_x {
                if graves.on_edge(gx, gz) && occ.kind(gx, gz) == CellKind::Grave {
                    occ.set(gx, gz, CellKind::FieldWall, true);
                }
            }
        }
    }
    let path_z = nave.max_z + 1;
    if path_z <= yard.max_z {
        for x in nave.min_x + 2..=nave.max_x - 2 {
            if matches!(occ.kind(x, path_z), CellKind::Green | CellKind::Eave) {
                occ.set(x, path_z, CellKind::Plaza, true);
            }
        }
    }
    let shrine = Rect::new(
        yard.min_x + 1,
        yard.max_z - 2,
        yard.min_x + 2,
        yard.max_z - 1,
    );
    if yard.contains(shrine.min_x, shrine.min_z)
        && matches!(occ.kind(shrine.min_x, shrine.min_z), CellKind::Green)
    {
        occ.fill(shrine, CellKind::Shrine, true);
    }
    scenes.push(Scene {
        kind: SceneKind::PilgrimChapel,
        rect: yard,
    });
}

fn place_charcoal_camp(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut blocked = keep_out.inflate(8);
    let mut found = None;
    for _ in 0..8 {
        let candidate = find_site(occ, grid, search, town, blocked, 26, 20, false, rng)
            .or_else(|| find_site(occ, grid, search, town, blocked, 22, 16, false, rng));
        let Some(yard) = candidate else {
            break;
        };
        if landmark_blocked(scenes, yard) || windmill_hits(lots, yard) {
            blocked = union_scene_rect(blocked, yard.inflate(8));
            continue;
        }
        found = Some(yard);
        break;
    }
    let Some(yard) = found else {
        return;
    };
    let (w, d) = BuildingKind::Cottage.size();
    let hut = Rect::new(
        yard.min_x + 2,
        yard.min_z + 2,
        yard.min_x + 1 + w,
        yard.min_z + 1 + d,
    );
    let hut2 = Rect::new(
        yard.max_x - w,
        yard.max_z - d,
        yard.max_x - 1,
        yard.max_z - 1,
    );
    if !grid.rect_is_poi_buildable(hut) {
        return;
    }
    occ.fill(yard, CellKind::Green, true);
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Cottage,
        hut,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    if grid.rect_is_poi_buildable(hut2) && !hut.intersects(hut2) {
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Cottage,
            hut2,
            Dir::North,
        );
    }
    scenes.push(Scene {
        kind: SceneKind::CharcoalCamp,
        rect: yard,
    });
}

fn place_walled_market(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut blocked = keep_out.inflate(8);
    let mut yard = None;
    for &(w, d) in &[(38, 32), (34, 28), (32, 26)] {
        for _ in 0..8 {
            let Some(candidate) =
                find_inland_site(occ, grid, search, town, blocked, w, d, true, rng)
            else {
                break;
            };
            if landmark_blocked(scenes, candidate) {
                blocked = union_scene_rect(blocked, candidate.inflate(4));
                continue;
            }
            yard = Some(candidate);
            break;
        }
        if yard.is_some() {
            break;
        }
    }
    let Some(yard) = yard else {
        return;
    };
    let (hw, hd) = BuildingKind::TownHall.size();
    let (sw, sd) = BuildingKind::Stall.size();
    if yard.width() < hw + 8 || yard.depth() < hd + 10 {
        return;
    }
    let inner = yard.deflate(1);
    let hall = Rect::new(
        inner.min_x + 3,
        inner.min_z + 2,
        inner.min_x + 2 + hw,
        inner.min_z + 1 + hd,
    );
    if !inner.contains(hall.min_x, hall.min_z) || !inner.contains(hall.max_x, hall.max_z) {
        return;
    }
    if !grid.rect_is_poi_buildable(hall) {
        return;
    }
    occ.fill(yard, CellKind::Green, true);
    occ.fill(inner, CellKind::Plaza, true);
    paint_staked_palisade(occ, inner);
    paint_palisade_gate(occ, inner, facing_town(yard, town));
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::TownHall,
        hall,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    paint_eaves(occ, hall);
    let (hx, _hz) = hall.center();
    let well = Rect::new(hx - 1, hall.max_z + 3, hx + 1, hall.max_z + 5);
    if inner.contains(well.min_x, well.min_z) && inner.contains(well.max_x, well.max_z) {
        let free = (well.min_x..=well.max_x)
            .all(|wx| (well.min_z..=well.max_z).all(|wz| occ.kind(wx, wz) == CellKind::Plaza));
        if free {
            occ.fill(well, CellKind::Well, true);
        }
    }
    let stalls = [
        Rect::new(
            inner.min_x + 2,
            hall.max_z + 3,
            inner.min_x + 1 + sw,
            hall.max_z + 2 + sd,
        ),
        Rect::new(
            inner.max_x - sw - 1,
            hall.max_z + 3,
            inner.max_x - 2,
            hall.max_z + 2 + sd,
        ),
        Rect::new(
            hx - sw / 2,
            inner.max_z - sd - 2,
            hx - sw / 2 + sw - 1,
            inner.max_z - 3,
        ),
    ];
    for stall in stalls {
        if !inner.contains(stall.min_x, stall.min_z) || !inner.contains(stall.max_x, stall.max_z) {
            continue;
        }
        if stall.intersects(hall) || stall.intersects(well) {
            continue;
        }
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Stall,
            stall,
            Dir::South,
        );
    }
    scenes.push(Scene {
        kind: SceneKind::WalledMarket,
        rect: yard,
    });
}

fn facing_town(yard: Rect, town: Rect) -> Dir {
    let (cx, cz) = yard.center();
    let (tx, tz) = town.center();
    if (tx - cx).abs() >= (tz - cz).abs() {
        if tx >= cx { Dir::East } else { Dir::West }
    } else if tz >= cz {
        Dir::South
    } else {
        Dir::North
    }
}

fn place_mill_hamlet(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    if scenes.iter().any(|scene| scene.kind == SceneKind::Harbour) {
        return;
    }
    let Some(yard) = find_mill_hamlet_site(occ, grid, search, town, keep_out, rng) else {
        return;
    };
    if landmark_blocked(scenes, yard)
        || scenes.iter().any(|scene| {
            matches!(
                scene.kind,
                SceneKind::Riverside | SceneKind::TollBridge | SceneKind::Harbour
            ) && scene.rect.inflate(24).intersects(yard)
        })
    {
        return;
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    if place_watermills(occ, grid, yard, lots, seed, 1) == 0 {
        return;
    }
    let _ = place_granary_in_yard(occ, grid, yard, lots, seed);
    let _ = place_mill_cottages(occ, grid, yard, lots, seed, 2);
    scenes.push(Scene {
        kind: SceneKind::MillHamlet,
        rect: mill_hamlet_scene_rect(occ, lots, yard),
    });
}

fn find_mill_hamlet_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 32;
    let d = 26;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 8;
    while z + d < search.max_z {
        let mut x = search.min_x + 8;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 10;
            if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if !riverside_yard_free(occ, rect) {
                continue;
            }
            let (cx, cz) = rect.center();
            let mut wet_cells = 0;
            let mut deep = 0;
            for zz in rect.min_z..=rect.max_z {
                for xx in rect.min_x..=rect.max_x {
                    if grid.is_dry(xx, zz) {
                        continue;
                    }
                    wet_cells += 1;
                    if grid.water_depth(xx, zz) >= 3 {
                        deep += 1;
                    }
                }
            }
            let mut wet_x = 0;
            let mut wet_z = 0;
            for xx in rect.min_x..=rect.max_x {
                if !grid.is_dry(xx, cz) {
                    wet_x += 1;
                }
            }
            for zz in rect.min_z..=rect.max_z {
                if !grid.is_dry(cx, zz) {
                    wet_z += 1;
                }
            }
            // A mill race wants a shallow stream, not a harbour basin or open sea.
            if deep >= 12 || wet_cells * 3 > rect.width() * rect.depth() || wet_x.min(wet_z) >= 14 {
                continue;
            }
            let wet = i32::from(!grid.is_dry(cx, cz))
                + i32::from(!grid.is_dry(rect.min_x + 4, cz))
                + i32::from(!grid.is_dry(rect.max_x - 4, cz))
                + i32::from(!grid.is_dry(cx, rect.min_z + 4))
                + i32::from(!grid.is_dry(cx, rect.max_z - 4));
            let banks = i32::from(grid.is_dry(cx, rect.min_z + 1))
                + i32::from(grid.is_dry(cx, rect.max_z - 1))
                + i32::from(grid.is_dry(rect.min_x + 1, cz))
                + i32::from(grid.is_dry(rect.max_x - 1, cz));
            if wet < 2 || banks < 2 {
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let score = wet * 8 + banks * 4 - (hi - lo) + rng.gen_range(0, 5);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 10;
    }
    best
}

fn mill_hamlet_scene_rect(occ: &Occupancy, lots: &[Lot], yard: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for lot in lots {
        if !matches!(
            lot.kind,
            BuildingKind::Watermill | BuildingKind::Barn | BuildingKind::Cottage
        ) || !yard.intersects(lot.rect)
        {
            continue;
        }
        grow(&mut rect, lot.rect.min_x, lot.rect.min_z);
        grow(&mut rect, lot.rect.max_x, lot.rect.max_z);
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::WaterWheel | CellKind::MillRace | CellKind::Sluice
            ) {
                grow(&mut rect, x, z);
            }
        }
    }
    rect.unwrap_or(yard).inflate(4)
}

fn place_quarry(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_quarry_site(occ, grid, search, town, keep_out, lots, scenes, rng) else {
        return;
    };
    if landmark_blocked(scenes, yard)
        || scenes.iter().any(|scene| {
            matches!(scene.kind, SceneKind::Mine | SceneKind::CastleRuin)
                && scene.rect.inflate(16).intersects(yard)
        })
    {
        return;
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    let (cx, cz) = yard.center();
    let downhill = quarry_downhill(grid, yard);
    // Wide stepped pit cut into the slope, leaving a rim for lodge, hut and heaps.
    let pit = match downhill {
        Dir::South => Rect::new(cx - 11, yard.min_z + 9, cx + 11, cz + 4),
        Dir::North => Rect::new(cx - 11, cz - 4, cx + 11, yard.max_z - 9),
        Dir::East => Rect::new(yard.min_x + 9, cz - 10, cx + 4, cz + 10),
        Dir::West => Rect::new(cx - 4, cz - 10, yard.max_x - 9, cz + 10),
    };
    occ.fill(pit, CellKind::CampCourt, true);
    let lodge = match downhill.opposite() {
        Dir::North => Rect::new(cx - 4, yard.min_z + 1, cx + 4, yard.min_z + 7),
        Dir::South => Rect::new(cx - 4, yard.max_z - 7, cx + 4, yard.max_z - 1),
        Dir::West => Rect::new(yard.min_x + 1, cz - 3, yard.min_x + 9, cz + 3),
        Dir::East => Rect::new(yard.max_x - 9, cz - 3, yard.max_x - 1, cz + 3),
    };
    for z in lodge.min_z..=lodge.max_z {
        for x in lodge.min_x..=lodge.max_x {
            if !occ.kind(x, z).is_castle() && occ.kind(x, z) != CellKind::Building {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    if force_lot_poi(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Blacksmith,
        lodge,
        downhill,
    )
    .is_none()
        && !lots
            .iter()
            .any(|lot| lot.kind == BuildingKind::Blacksmith && yard.intersects(lot.rect))
    {
        let id = lots.iter().map(|lot| lot.id).max().unwrap_or(0) + 1;
        let lot = Lot::plain_new(
            id,
            BuildingKind::Blacksmith,
            lodge,
            downhill,
            seed ^ (u64::from(id) << 8),
        );
        occ.fill_building(lodge, id, true);
        lots.push(lot);
    }
    let (hw, hd) = BuildingKind::Cottage.size();
    let hut_pads = match downhill.opposite() {
        Dir::North => [
            Rect::new(
                (cx + 6).min(yard.max_x - hw),
                yard.min_z + 1,
                (cx + 5 + hw).min(yard.max_x - 1),
                yard.min_z + hd,
            ),
            Rect::new(
                (cx - 5 - hw).max(yard.min_x + 1),
                yard.min_z + 1,
                (cx - 6).max(yard.min_x + hw),
                yard.min_z + hd,
            ),
        ],
        Dir::South => [
            Rect::new(
                (cx + 6).min(yard.max_x - hw),
                yard.max_z - hd,
                (cx + 5 + hw).min(yard.max_x - 1),
                yard.max_z - 1,
            ),
            Rect::new(
                (cx - 5 - hw).max(yard.min_x + 1),
                yard.max_z - hd,
                (cx - 6).max(yard.min_x + hw),
                yard.max_z - 1,
            ),
        ],
        Dir::West => [
            Rect::new(
                yard.min_x + 1,
                (cz + 5).min(yard.max_z - hd),
                yard.min_x + hw,
                (cz + 4 + hd).min(yard.max_z - 1),
            ),
            Rect::new(
                yard.min_x + 1,
                (cz - 4 - hd).max(yard.min_z + 1),
                yard.min_x + hw,
                (cz - 5).max(yard.min_z + hd),
            ),
        ],
        Dir::East => [
            Rect::new(
                yard.max_x - hw,
                (cz + 5).min(yard.max_z - hd),
                yard.max_x - 1,
                (cz + 4 + hd).min(yard.max_z - 1),
            ),
            Rect::new(
                yard.max_x - hw,
                (cz - 4 - hd).max(yard.min_z + 1),
                yard.max_x - 1,
                (cz - 5).max(yard.min_z + hd),
            ),
        ],
    };
    let mut hut = hut_pads[0];
    for pad in hut_pads {
        if !yard.contains(pad.min_x, pad.min_z) || !yard.contains(pad.max_x, pad.max_z) {
            continue;
        }
        if pad.intersects(lodge) || pad.intersects(pit) {
            continue;
        }
        if force_lot(occ, grid, lots, seed, BuildingKind::Cottage, pad, downhill).is_some() {
            hut = pad;
            break;
        }
    }
    let cranes = match downhill {
        Dir::South | Dir::North => [
            Rect::new(pit.min_x - 4, cz - 1, pit.min_x - 2, cz + 1),
            Rect::new(pit.max_x + 2, cz - 1, pit.max_x + 4, cz + 1),
        ],
        Dir::East | Dir::West => [
            Rect::new(cx - 1, pit.min_z - 4, cx + 1, pit.min_z - 2),
            Rect::new(cx - 1, pit.max_z + 2, cx + 1, pit.max_z + 4),
        ],
    };
    for pad in cranes {
        if yard.contains(pad.min_x, pad.min_z) && yard.contains(pad.max_x, pad.max_z) {
            occ.fill(pad, CellKind::Crane, true);
        }
        // Jib occupancy over the pit so the boom hangs above the benches.
        let (mx, mz) = pad.center();
        let (px, pz) = pit.center();
        let toward = if (px - mx).abs() >= (pz - mz).abs() {
            if px >= mx { Dir::East } else { Dir::West }
        } else if pz >= mz {
            Dir::South
        } else {
            Dir::North
        };
        for boom in 1..=7 {
            let bx = mx + toward.dx() * boom;
            let bz = mz + toward.dz() * boom;
            if !yard.contains(bx, bz) {
                break;
            }
            if matches!(
                occ.kind(bx, bz),
                CellKind::CampCourt | CellKind::Green | CellKind::Empty | CellKind::Crane
            ) {
                occ.set(bx, bz, CellKind::Crane, true);
            }
        }
    }
    let stacks = match downhill {
        Dir::South => [
            Rect::new(pit.min_x - 5, pit.max_z - 1, pit.min_x - 2, pit.max_z + 2),
            Rect::new(pit.max_x + 2, pit.max_z - 1, pit.max_x + 5, pit.max_z + 2),
        ],
        Dir::North => [
            Rect::new(pit.min_x - 5, pit.min_z - 2, pit.min_x - 2, pit.min_z + 1),
            Rect::new(pit.max_x + 2, pit.min_z - 2, pit.max_x + 5, pit.min_z + 1),
        ],
        Dir::East => [
            Rect::new(pit.max_x - 1, pit.min_z - 5, pit.max_x + 2, pit.min_z - 2),
            Rect::new(pit.max_x - 1, pit.max_z + 2, pit.max_x + 2, pit.max_z + 5),
        ],
        Dir::West => [
            Rect::new(pit.min_x - 2, pit.min_z - 5, pit.min_x + 1, pit.min_z - 2),
            Rect::new(pit.min_x - 2, pit.max_z + 2, pit.min_x + 1, pit.max_z + 5),
        ],
    };
    for pad in stacks {
        if yard.contains(pad.min_x, pad.min_z) && yard.contains(pad.max_x, pad.max_z) {
            occ.fill(pad, CellKind::CutStone, true);
        }
    }
    let extra_stack = match downhill {
        Dir::South => Rect::new(cx - 2, pit.max_z + 2, cx + 2, pit.max_z + 4),
        Dir::North => Rect::new(cx - 2, pit.min_z - 4, cx + 2, pit.min_z - 2),
        Dir::East => Rect::new(pit.max_x + 2, cz - 2, pit.max_x + 4, cz + 2),
        Dir::West => Rect::new(pit.min_x - 4, cz - 2, pit.min_x - 2, cz + 2),
    };
    if yard.contains(extra_stack.min_x, extra_stack.min_z)
        && yard.contains(extra_stack.max_x, extra_stack.max_z)
        && !extra_stack.intersects(lodge)
        && !extra_stack.intersects(hut)
    {
        occ.fill(extra_stack, CellKind::CutStone, true);
    }
    let track = match downhill {
        Dir::South => Rect::new(cx - 1, pit.max_z + 1, cx, yard.max_z.min(pit.max_z + 5)),
        Dir::North => Rect::new(cx - 1, yard.min_z.max(pit.min_z - 5), cx, pit.min_z - 1),
        Dir::East => Rect::new(pit.max_x + 1, cz - 1, yard.max_x.min(pit.max_x + 5), cz),
        Dir::West => Rect::new(yard.min_x.max(pit.min_x - 5), cz - 1, pit.min_x - 1, cz),
    };
    if yard.contains(track.min_x, track.min_z) && yard.contains(track.max_x, track.max_z) {
        occ.fill(track, CellKind::MineRail, true);
    }
    let spoils = match downhill {
        Dir::South => [
            Rect::new(yard.min_x + 1, yard.max_z - 6, cx - 3, yard.max_z),
            Rect::new(cx + 3, yard.max_z - 6, yard.max_x - 1, yard.max_z),
        ],
        Dir::North => [
            Rect::new(yard.min_x + 1, yard.min_z, cx - 3, yard.min_z + 6),
            Rect::new(cx + 3, yard.min_z, yard.max_x - 1, yard.min_z + 6),
        ],
        Dir::East => [
            Rect::new(yard.max_x - 6, yard.min_z + 1, yard.max_x, cz - 3),
            Rect::new(yard.max_x - 6, cz + 3, yard.max_x, yard.max_z - 1),
        ],
        Dir::West => [
            Rect::new(yard.min_x, yard.min_z + 1, yard.min_x + 6, cz - 3),
            Rect::new(yard.min_x, cz + 3, yard.min_x + 6, yard.max_z - 1),
        ],
    };
    for spoil in spoils {
        if yard.contains(spoil.min_x, spoil.min_z) && yard.contains(spoil.max_x, spoil.max_z) {
            occ.fill(spoil, CellKind::MineSpoil, true);
        }
    }
    scenes.push(Scene {
        kind: SceneKind::Quarry,
        rect: yard,
    });
}

pub(crate) fn mill_sail_keepout(lots: &[Lot], rect: Rect) -> bool {
    windmill_hits(lots, rect)
}

fn find_quarry_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &[Lot],
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    let mut best = None;
    let mut best_score = i32::MIN;
    for &(w, d) in &[(48, 36), (40, 32), (36, 28)] {
        let mut z = search.min_z + 8;
        while z + d < search.max_z {
            let mut x = search.min_x + 8;
            while x + w < search.max_x {
                let rect = Rect::new(x, z, x + w - 1, z + d - 1);
                x += 12;
                if town.inflate(10).intersects(rect) || keep_out.intersects(rect) {
                    continue;
                }
                if landmark_blocked(scenes, rect) {
                    continue;
                }
                if mill_sail_keepout(lots, rect.inflate(4)) {
                    continue;
                }
                if !site_ok(occ, grid, rect, 18) {
                    continue;
                }
                if !rect_is_inland(grid, rect, 8) {
                    continue;
                }
                if !riverside_yard_free(occ, rect) {
                    continue;
                }
                let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                let relief = hi - lo;
                if relief < 1 {
                    continue;
                }
                let mean = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                let score = relief.clamp(0, 20) * 8 + mean / 4 + rng.gen_range(0, 6);
                if score > best_score {
                    best_score = score;
                    best = Some(rect);
                }
            }
            z += 10;
        }
        if best.is_some() {
            break;
        }
    }
    best
}

pub(crate) fn quarry_downhill(grid: &HeightGrid, yard: Rect) -> Dir {
    let (cx, cz) = yard.center();
    let n = grid.height(cx, yard.min_z);
    let s = grid.height(cx, yard.max_z);
    let e = grid.height(yard.max_x, cz);
    let w = grid.height(yard.min_x, cz);
    let lo = n.min(s).min(e).min(w);
    if s == lo {
        Dir::South
    } else if n == lo {
        Dir::North
    } else if e == lo {
        Dir::East
    } else {
        Dir::West
    }
}

fn place_granary_in_yard(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
) -> bool {
    // Compact raised granary, not a full 14×10 barn.
    let (bw, bd) = (8, 7);
    let pads = [
        Rect::new(
            yard.min_x + 2,
            yard.min_z + 2,
            yard.min_x + 1 + bw,
            yard.min_z + 1 + bd,
        ),
        Rect::new(
            yard.max_x - 1 - bw,
            yard.max_z - 1 - bd,
            yard.max_x - 2,
            yard.max_z - 2,
        ),
        Rect::new(
            yard.min_x + 2,
            yard.max_z - 1 - bd,
            yard.min_x + 1 + bw,
            yard.max_z - 2,
        ),
        Rect::new(
            yard.max_x - 1 - bw,
            yard.min_z + 2,
            yard.max_x - 2,
            yard.min_z + 1 + bd,
        ),
    ];
    for pad in pads {
        if !yard.contains(pad.min_x, pad.min_z) || !yard.contains(pad.max_x, pad.max_z) {
            continue;
        }
        if mill_pad_blocked(occ, pad) {
            continue;
        }
        if force_lot(occ, grid, lots, seed, BuildingKind::Barn, pad, Dir::South).is_some() {
            return true;
        }
    }
    false
}

fn place_mill_cottages(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    limit: usize,
) -> usize {
    let (w, d) = BuildingKind::Cottage.size();
    let mut n = 0;
    for z in (yard.min_z + 1)..yard.max_z {
        for x in (yard.min_x + 1)..yard.max_x {
            if n >= limit {
                return n;
            }
            let pad = Rect::new(x, z, x + w - 1, z + d - 1);
            if !yard.contains(pad.min_x, pad.min_z) || !yard.contains(pad.max_x, pad.max_z) {
                continue;
            }
            if mill_pad_blocked(occ, pad) {
                continue;
            }
            if force_lot(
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
                n += 1;
            }
        }
    }
    n
}

fn place_beacon_chain(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut placed = 0;
    for _ in 0..6 {
        if placed >= 3 {
            break;
        }
        let Some(rect) = find_peak_site(occ, grid, search, town, keep_out.inflate(8), 7, 7, 0, rng)
        else {
            break;
        };
        let too_close = scenes.iter().any(|scene| {
            matches!(
                scene.kind,
                SceneKind::Watchtower | SceneKind::Beacon | SceneKind::HermitTower
            ) && scene.rect.inflate(20).intersects(rect)
        });
        if too_close || landmark_blocked(scenes, rect) {
            occ.fill(rect, CellKind::Green, true);
            continue;
        }
        occ.fill(rect, CellKind::Green, true);
        let fire = Rect::new(
            rect.min_x + 2,
            rect.min_z + 2,
            rect.max_x - 2,
            rect.max_z - 2,
        );
        occ.fill(fire, CellKind::Beacon, true);
        scenes.push(Scene {
            kind: SceneKind::Beacon,
            rect,
        });
        placed += 1;
    }
}

fn place_toll_bridge(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    if scenes
        .iter()
        .any(|scene| scene.kind == SceneKind::TollBridge)
    {
        return;
    }
    let Some(yard) = find_toll_site(occ, grid, search, town, keep_out, lots, scenes, rng) else {
        return;
    };
    let Some((along_x, line, _)) = toll_crossing(grid, yard) else {
        return;
    };
    let (tw, td) = BuildingKind::Watchtower.size();
    let Some(gate) = toll_gate_pad(grid, yard, along_x, line, tw, td) else {
        return;
    };
    evict_lots_from(occ, lots, yard);
    evict_mills_hitting_rect(occ, lots, yard);
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    if along_x {
        for x in yard.min_x..=yard.max_x {
            if !grid.is_dry(x, line) {
                occ.set(x, line, CellKind::Bridge, true);
                occ.set(x, line - 1, CellKind::Bridge, true);
                occ.set(x, line + 1, CellKind::Bridge, true);
            }
        }
    } else {
        for z in yard.min_z..=yard.max_z {
            if !grid.is_dry(line, z) {
                occ.set(line, z, CellKind::Bridge, true);
                occ.set(line - 1, z, CellKind::Bridge, true);
                occ.set(line + 1, z, CellKind::Bridge, true);
            }
        }
    }
    let facing = if along_x { Dir::East } else { Dir::South };
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Watchtower,
        gate,
        facing,
    )
    .is_none()
    {
        for z in gate.min_z..=gate.max_z {
            for x in gate.min_x..=gate.max_x {
                if !occ.kind(x, z).is_castle() {
                    occ.set(x, z, CellKind::Green, true);
                }
            }
        }
        if force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Watchtower,
            gate,
            facing,
        )
        .is_none()
        {
            return;
        }
    }
    let (cw, cd) = BuildingKind::Cottage.size();
    let (gx0, gz0) = gate.center();
    for (ox, oz) in [
        (gate.max_x + 2, gate.min_z),
        (gate.min_x - cw - 1, gate.min_z),
        (gate.min_x, gate.max_z + 2),
        (gate.min_x, gate.min_z - cd - 1),
    ] {
        let booth = Rect::new(ox, oz, ox + cw - 1, oz + cd - 1);
        if !yard.contains(booth.min_x, booth.min_z) || !yard.contains(booth.max_x, booth.max_z) {
            continue;
        }
        if !grid.rect_is_poi_buildable(booth) {
            continue;
        }
        let (bx, bz) = booth.center();
        let face = if (gx0 - bx).abs() >= (gz0 - bz).abs() {
            if gx0 >= bx { Dir::East } else { Dir::West }
        } else if gz0 >= bz {
            Dir::South
        } else {
            Dir::North
        };
        if force_lot_poi(occ, grid, lots, seed, BuildingKind::Cottage, booth, face).is_some() {
            break;
        }
    }
    let (gx, gz) = (gx0, gz0);
    for dir in Dir::ALL {
        let nx = gx + dir.dx() * 4;
        let nz = gz + dir.dz() * 4;
        if occ.kind(nx, nz) == CellKind::Bridge {
            occ.set(nx, nz, CellKind::PalisadeGate, true);
            occ.set(nx + dir.dz(), nz + dir.dx(), CellKind::Palisade, true);
            occ.set(nx - dir.dz(), nz - dir.dx(), CellKind::Palisade, true);
        }
    }
    scenes.push(Scene {
        kind: SceneKind::TollBridge,
        rect: yard,
    });
}

fn toll_site_blocked(scenes: &[Scene], rect: Rect) -> bool {
    scenes.iter().any(|scene| {
        if !matches!(
            scene.kind,
            SceneKind::PillagerStronghold
                | SceneKind::RuinedCastle
                | SceneKind::Gorge
                | SceneKind::Harbour
                | SceneKind::Cathedral
                | SceneKind::CathedralCity
                | SceneKind::Riverside
                | SceneKind::MillHamlet
                | SceneKind::MountainFortress
                | SceneKind::Vineyard
                | SceneKind::Manor
                | SceneKind::HuntingLodge
        ) {
            return false;
        }
        scene.rect.intersects(rect)
    })
}

fn find_toll_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &[Lot],
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 32;
    let d = 36;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 8;
    while z + d < search.max_z {
        let mut x = search.min_x + 8;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 12;
            if town.inflate(12).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if toll_site_blocked(scenes, rect) {
                continue;
            }
            if !toll_yard_open(occ, rect) {
                continue;
            }
            if windmill_hits(lots, rect) {
                continue;
            }
            let mut blocked = false;
            'cells: for z in rect.min_z..=rect.max_z {
                for x in rect.min_x..=rect.max_x {
                    if matches!(
                        occ.kind(x, z),
                        CellKind::Lighthouse | CellKind::WindSail | CellKind::Beacon
                    ) {
                        blocked = true;
                        break 'cells;
                    }
                }
            }
            if blocked {
                continue;
            }
            let Some((along_x, line, wet)) = toll_crossing(grid, rect) else {
                continue;
            };
            let banks = if along_x {
                i32::from(grid.is_dry(rect.min_x + 1, line))
                    + i32::from(grid.is_dry(rect.max_x - 1, line))
            } else {
                i32::from(grid.is_dry(line, rect.min_z + 1))
                    + i32::from(grid.is_dry(line, rect.max_z - 1))
            };
            let (tw, td) = BuildingKind::Watchtower.size();
            if toll_gate_pad(grid, rect, along_x, line, tw, td).is_none() {
                continue;
            }
            let score =
                wet * 4 + banks * 4 + i32::from(near_road(occ, rect)) * 20 + rng.gen_range(0, 5);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 10;
    }
    best
}

fn toll_crossing(grid: &HeightGrid, yard: Rect) -> Option<(bool, i32, i32)> {
    let mut best_row = (yard.min_z, 0);
    for z in yard.min_z..=yard.max_z {
        let mut n = 0;
        for x in yard.min_x..=yard.max_x {
            if !grid.is_dry(x, z) {
                n += 1;
            }
        }
        if n > best_row.1 {
            best_row = (z, n);
        }
    }
    let mut best_col = (yard.min_x, 0);
    for x in yard.min_x..=yard.max_x {
        let mut n = 0;
        for z in yard.min_z..=yard.max_z {
            if !grid.is_dry(x, z) {
                n += 1;
            }
        }
        if n > best_col.1 {
            best_col = (x, n);
        }
    }
    if best_row.1 >= best_col.1 && best_row.1 >= 6 {
        Some((true, best_row.0, best_row.1))
    } else if best_col.1 >= 6 {
        Some((false, best_col.0, best_col.1))
    } else {
        None
    }
}

fn toll_yard_open(occ: &Occupancy, rect: Rect) -> bool {
    let mut ok = 0;
    let mut n = 0;
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            n += 1;
            if riverside_reclaim(occ.kind(x, z))
                || matches!(
                    occ.kind(x, z),
                    CellKind::Road
                        | CellKind::RoadStairN
                        | CellKind::RoadStairS
                        | CellKind::RoadStairE
                        | CellKind::RoadStairW
                        | CellKind::Bridge
                        | CellKind::Building
                        | CellKind::Eave
                )
            {
                ok += 1;
            }
        }
    }
    n > 0 && ok * 4 >= n * 3
}

fn toll_gate_pad(
    grid: &HeightGrid,
    yard: Rect,
    along_x: bool,
    line: i32,
    w: i32,
    d: i32,
) -> Option<Rect> {
    let mut best = None;
    let mut best_dist = i32::MAX;
    let mut z = yard.min_z;
    while z + d - 1 <= yard.max_z {
        let mut x = yard.min_x;
        while x + w - 1 <= yard.max_x {
            let pad = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 3;
            if !grid.rect_is_poi_buildable(pad) {
                continue;
            }
            let mut near_water = false;
            'water: for pz in pad.min_z - 2..=pad.max_z + 2 {
                for px in pad.min_x - 2..=pad.max_x + 2 {
                    if yard.contains(px, pz) && !grid.is_dry(px, pz) {
                        near_water = true;
                        break 'water;
                    }
                }
            }
            if !near_water {
                continue;
            }
            let (cx, cz) = pad.center();
            let dist = if along_x {
                (cz - line).abs()
            } else {
                (cx - line).abs()
            };
            if dist < best_dist {
                best_dist = dist;
                best = Some(pad);
            }
        }
        z += 3;
    }
    best
}

fn place_hermit_tower(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(rect) = find_peak_site(occ, grid, search, town, keep_out, 7, 7, 2, rng)
        .or_else(|| find_peak_site(occ, grid, search, town, keep_out, 5, 5, 2, rng))
    else {
        return;
    };
    let (cx, cz) = rect.center();
    for dz in -3..=3 {
        for dx in -3..=3 {
            let dist2 = dx * dx + dz * dz;
            if dist2 <= 8 {
                occ.set(cx + dx, cz + dz, CellKind::WatchPost, true);
            } else if dist2 <= 13 && dz >= 2 {
                occ.set(cx + dx, cz + dz, CellKind::Orchard, true);
            }
        }
    }
    scenes.push(Scene {
        kind: SceneKind::HermitTower,
        rect,
    });
}

fn place_stone_circle(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_site(
        occ,
        grid,
        search,
        town,
        keep_out.inflate(8),
        17,
        17,
        false,
        rng,
    )
    .or_else(|| {
        find_site(
            occ,
            grid,
            search,
            town,
            keep_out.inflate(8),
            13,
            13,
            false,
            rng,
        )
    }) else {
        return;
    };
    occ.fill(yard, CellKind::Green, true);
    let (cx, cz) = yard.center();
    occ.set(cx, cz, CellKind::Fountain, true);
    for (dx, dz) in [
        (0, -6),
        (4, -5),
        (6, 0),
        (4, 5),
        (0, 6),
        (-4, 5),
        (-6, 0),
        (-4, -5),
        (0, -2),
        (2, 0),
        (0, 2),
        (-2, 0),
    ] {
        occ.set(cx + dx, cz + dz, CellKind::StandingStone, true);
    }
    occ.set(cx + 5, cz - 5, CellKind::StandingStone, true);
    occ.set(cx + 6, cz - 5, CellKind::StandingStone, true);
    scenes.push(Scene {
        kind: SceneKind::StoneCircle,
        rect: yard,
    });
}

fn place_crossroads_gallows(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut best = None;
    let mut best_score = i32::MIN;
    let pad = town.inflate(28);
    let mut z = search.min_z + 8;
    while z + 4 < search.max_z {
        let mut x = search.min_x + 8;
        while x + 4 < search.max_x {
            x += 7;
            if pad.contains(x, z) || keep_out.contains(x, z) {
                continue;
            }
            if civic_nearby(occ, x, z, 4) {
                continue;
            }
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
            let arms = Dir::ALL
                .iter()
                .filter(|dir| {
                    matches!(
                        occ.kind(x + dir.dx(), z + dir.dz()),
                        CellKind::Road
                            | CellKind::RoadStairN
                            | CellKind::RoadStairS
                            | CellKind::RoadStairE
                            | CellKind::RoadStairW
                            | CellKind::Bridge
                    )
                })
                .count();
            if arms < 3 {
                continue;
            }
            let rect = Rect::new(x - 2, z - 2, x + 2, z + 2);
            if !occ.bounds.contains(rect.min_x, rect.min_z)
                || !occ.bounds.contains(rect.max_x, rect.max_z)
            {
                continue;
            }
            if !grid.rect_is_dry(rect) {
                continue;
            }
            if landmark_blocked(scenes, rect) {
                continue;
            }
            let score = arms as i32 * 20 + rng.gen_range(0, 6);
            if score > best_score {
                best_score = score;
                best = Some((x, z, rect));
            }
        }
        z += 7;
    }
    let Some((jx, jz, rect)) = best.or_else(|| {
        find_site_near_road(occ, grid, search, town, keep_out.inflate(16), 5, 5, rng).and_then(
            |rect| {
                let (cx, cz) = rect.center();
                if civic_nearby(occ, cx, cz, 4) {
                    None
                } else {
                    Some((cx, cz, rect))
                }
            },
        )
    }) else {
        return;
    };
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::Empty | CellKind::Green | CellKind::Farm | CellKind::FarmEdge
            ) {
                occ.set(x, z, CellKind::Plaza, true);
            }
        }
    }
    occ.set(jx, jz, CellKind::Gallows, true);
    scenes.push(Scene {
        kind: SceneKind::Gallows,
        rect,
    });
}

fn civic_nearby(occ: &Occupancy, x: i32, z: i32, r: i32) -> bool {
    for dz in -r..=r {
        for dx in -r..=r {
            if matches!(
                occ.kind(x + dx, z + dz),
                CellKind::Building
                    | CellKind::Eave
                    | CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Market
                    | CellKind::CathedralNave
                    | CellKind::CathedralTransept
                    | CellKind::CathedralChoir
                    | CellKind::CathedralTower
                    | CellKind::CastleKeep
                    | CellKind::CastleHall
                    | CellKind::CastleWall
            ) {
                return true;
            }
        }
    }
    false
}

/// Piers, cog ships, warehouses and a lighthouse after wet cells are remapped.
pub fn paint_harbour_town(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    _rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut docks = Vec::new();
    let mut harbors = Vec::new();
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::Gorge && scene.rect.contains(x, z))
            {
                continue;
            }
            match occ.kind(x, z) {
                CellKind::Dock => docks.push((x, z)),
                CellKind::Harbor => harbors.push((x, z)),
                _ => {}
            }
        }
    }
    if docks.is_empty() {
        claim_large_water_docks(occ, grid, search, &harbors, &mut docks);
    }
    docks.retain(|&(x, z)| berth_on_large_water(occ, grid, search, x, z));
    harbors.retain(|&(x, z)| water_body_ok(grid, search, x, z));
    if docks.is_empty() {
        claim_large_water_docks(occ, grid, search, &harbors, &mut docks);
    }
    if docks.is_empty() {
        return;
    }
    let mut min_x = i32::MAX;
    let mut min_z = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_z = i32::MIN;
    for &(x, z) in &docks {
        min_x = min_x.min(x);
        min_z = min_z.min(z);
        max_x = max_x.max(x);
        max_z = max_z.max(z);
    }
    evict_mills_hitting_rect(
        occ,
        lots,
        Rect::new(min_x, min_z, max_x, max_z).inflate(MILL_SAIL_RADIUS + 8),
    );
    paint_inner_sea_quay(occ, grid, lots, town, scenes);
    paint_shoreline_quay(occ, grid, lots, search, &docks, scenes);
    paint_harbour_quay(occ, grid, lots, search, &docks, scenes);
    paint_breakwater(occ, grid, search, &docks);
    for (i, &(x, z)) in docks.iter().enumerate() {
        if i % 4 != 0 {
            continue;
        }
        let Some(dir) = harbour_out(occ, grid, x, z) else {
            continue;
        };
        for step in 1..=12 {
            let px = x + dir.dx() * step;
            let pz = z + dir.dz() * step;
            if !search.contains(px, pz) {
                break;
            }
            if wet_berth(occ, grid, px, pz) {
                occ.set(px, pz, CellKind::Dock, true);
            }
        }
    }
    let _ = place_harbour_cog(occ, grid, search, &docks);
    let mut boats = 0;
    for &(x, z) in &docks {
        if boats >= 5 {
            break;
        }
        let Some(dir) = harbour_out(occ, grid, x, z) else {
            continue;
        };
        let side = match dir {
            Dir::North | Dir::South => Dir::East,
            Dir::East | Dir::West => Dir::South,
        };
        for step in [3, 4, 6, 8] {
            for offset in [2, -2, 4, -4] {
                if boats >= 5 {
                    break;
                }
                let bx = x + dir.dx() * step + side.dx() * offset;
                let bz = z + dir.dz() * step + side.dz() * offset;
                if place_hull(occ, grid, search, bx, bz, dir, false) {
                    boats += 1;
                }
            }
        }
    }
    if boats < 5 {
        for &(x, z) in &harbors {
            if boats >= 5 {
                break;
            }
            if let Some(dir) = harbour_out(occ, grid, x, z)
                && place_hull(occ, grid, search, x, z, dir, false)
            {
                boats += 1;
            }
        }
    }
    if boats < 3 {
        force_harbour_boat(occ, grid, search, &docks);
    }
    // Booms after the cog and skiffs so the jib does not steal the berth.
    paint_harbour_cranes(occ, grid, search, &docks, scenes);
    paint_harbour_buildings(occ, grid, lots, seed, town, min_x, min_z, max_x, max_z);
    paint_harbour_fishing_huts(occ, grid, lots, seed, min_x, min_z, max_x, max_z);
    paint_lighthouse(occ, search);
    paint_shipyard(occ, grid, lots, seed, search, town, &docks, scenes);
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::Ship
                    | CellKind::Boat
                    | CellKind::Quay
                    | CellKind::Crane
                    | CellKind::Dock
                    | CellKind::Breakwater
                    | CellKind::Lighthouse
                    | CellKind::Slipway
                    | CellKind::Ropewalk
                    | CellKind::Sawpit
            ) {
                min_x = min_x.min(x);
                min_z = min_z.min(z);
                max_x = max_x.max(x);
                max_z = max_z.max(z);
            }
        }
    }
    scenes.push(Scene {
        kind: SceneKind::Harbour,
        rect: harbour_focus_rect(occ, Rect::new(min_x, min_z, max_x, max_z)),
    });
}

fn paint_shipyard(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    search: Rect,
    town: Rect,
    docks: &[(i32, i32)],
    scenes: &mut Vec<Scene>,
) {
    if !PLACE_SHIPYARD {
        return;
    }
    if scenes.iter().any(|scene| scene.kind == SceneKind::Shipyard) {
        return;
    }
    let mut starts = Vec::new();
    for &(x, z) in docks {
        starts.push((x, z));
    }
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if !grid.is_dry(x, z) || town.contains(x, z) {
                continue;
            }
            if !Dir::ALL
                .iter()
                .any(|dir| !grid.is_dry(x + dir.dx(), z + dir.dz()))
            {
                continue;
            }
            if shipyard_claimable(occ.kind(x, z))
                || matches!(
                    occ.kind(x, z),
                    CellKind::Quay | CellKind::Green | CellKind::Harbor | CellKind::Dock
                )
            {
                starts.push((x, z));
            }
        }
    }
    let mut best: Option<(i32, i32, Dir, i32)> = None;
    for &(x, z) in &starts {
        if !grid.is_dry(x, z) {
            continue;
        }
        let Some(out) = harbour_open_dir(occ, grid, x, z) else {
            continue;
        };
        let (wx, wz) = (x + out.dx(), z + out.dz());
        if !water_body_ok(grid, search, wx, wz) {
            continue;
        }
        if near_lighthouse(occ, x, z, 18)
            || near_castle(occ, x, z, 28)
            || yard_touches_castle(occ, x, z, out)
            || curtain_seaward(occ, x, z, out, 16)
            || boxed_by_walls(occ, x, z, out)
        {
            continue;
        }
        let frontage = seaward_frontage(occ, grid, x, z, out);
        if frontage < 180 {
            continue;
        }
        let mut score = frontage;
        let mut dry = 0;
        let mut seaward_wet = 0;
        let mut slip_wet = 0;
        let mut hmin = i32::MAX;
        let mut hmax = i32::MIN;
        let mut blocked = false;
        for along in -14..=18 {
            for across in -8..=12 {
                let (sx, sz) = yard_at(x, z, out, along, across);
                if !search.contains(sx, sz) {
                    continue;
                }
                let here = occ.kind(sx, sz);
                if here.is_castle()
                    || matches!(
                        here,
                        CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                    )
                {
                    if along >= -2 {
                        score -= 80;
                    } else {
                        score -= 20;
                    }
                }
                match here {
                    CellKind::Ship | CellKind::Lighthouse | CellKind::Breakwater => {
                        if (0..=16).contains(&along) && across.abs() <= 4 {
                            blocked = true;
                        }
                        score -= 40;
                    }
                    CellKind::Building => score -= 6,
                    _ => {}
                }
                if grid.is_dry(sx, sz) {
                    dry += 1;
                    let h = grid.height(sx, sz);
                    hmin = hmin.min(h);
                    hmax = hmax.max(h);
                    if along <= 0 {
                        score += 2;
                    }
                } else if along > 0 {
                    seaward_wet += 1;
                    score += 6;
                    if along <= 16 && across.abs() <= 2 {
                        slip_wet += 1;
                    }
                }
            }
        }
        if blocked || dry < 20 || seaward_wet < 24 || slip_wet < 8 {
            continue;
        }
        score += slip_wet * 6;
        if hmax > hmin {
            score -= (hmax - hmin).min(20) * 2;
        }
        if best.is_none_or(|(_, _, _, s)| score > s) {
            best = Some((x, z, out, score));
        }
    }
    let Some((x, z, out, _)) = best else {
        return;
    };
    let mut min_x = i32::MAX;
    let mut min_z = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_z = i32::MIN;
    let mut grow = |sx: i32, sz: i32| {
        min_x = min_x.min(sx);
        min_z = min_z.min(sz);
        max_x = max_x.max(sx);
        max_z = max_z.max(sz);
    };
    // Spread apron so ropewalk, slip, crane and pier do not sit on top of each other.
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -14,
        4,
        -14,
        16,
        CellKind::Green,
        true,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -8,
        18,
        -5,
        5,
        CellKind::Slipway,
        false,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -24,
        -16,
        -6,
        6,
        CellKind::Ropewalk,
        true,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -14,
        -11,
        -12,
        -9,
        CellKind::CutStone,
        true,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -14,
        -11,
        10,
        13,
        CellKind::CutStone,
        true,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -14,
        -10,
        -8,
        -6,
        CellKind::Sawpit,
        true,
        &mut grow,
    );
    // Treadwheel pad on dry land beside the slip, jib reaching toward the hull.
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -7,
        -3,
        8,
        12,
        CellKind::Crane,
        true,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        -5,
        -5,
        4,
        7,
        CellKind::Crane,
        false,
        &mut grow,
    );
    shipyard_fill(
        occ,
        grid,
        search,
        x,
        z,
        out,
        3,
        10,
        12,
        14,
        CellKind::Dock,
        false,
        &mut grow,
    );
    // Bow inland (high on the slip), stern toward the water.
    let (hull_cx, hull_cz) = yard_at(x, z, out, -2, 0);
    let hull = hull_rect(hull_cx, hull_cz, out, SLIP_HULL_LEN, SLIP_HULL_BEAM);
    let mut hull_ok = true;
    for hz in hull.min_z..=hull.max_z {
        for hx in hull.min_x..=hull.max_x {
            if !search.contains(hx, hz)
                || matches!(
                    occ.kind(hx, hz),
                    CellKind::Lighthouse
                        | CellKind::Building
                        | CellKind::Breakwater
                        | CellKind::Ropewalk
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                )
                || occ.kind(hx, hz).is_castle()
            {
                hull_ok = false;
            }
        }
    }
    if hull_ok {
        for hz in hull.min_z..=hull.max_z {
            for hx in hull.min_x..=hull.max_x {
                if occ.kind(hx, hz) == CellKind::Crane {
                    continue;
                }
                occ.set(hx, hz, CellKind::Ship, true);
                grow(hx, hz);
            }
        }
    }
    for (along, across) in [(5, 15), (9, 15), (7, 19)] {
        let (boat_cx, boat_cz) = yard_at(x, z, out, along, across);
        let boat = hull_rect(boat_cx, boat_cz, out, 5, 3);
        for bz in boat.min_z..=boat.max_z {
            for bx in boat.min_x..=boat.max_x {
                if !search.contains(bx, bz) {
                    continue;
                }
                let here = occ.kind(bx, bz);
                if shipyard_claimable(here)
                    || matches!(here, CellKind::Harbor | CellKind::Dock | CellKind::Green)
                {
                    occ.set(bx, bz, CellKind::Boat, true);
                    grow(bx, bz);
                }
            }
        }
    }
    let facing = out.opposite();
    let (ww, wd) = BuildingKind::Blacksmith.size();
    let mut workshop = None;
    for (along, across) in [(-18, 12), (-16, -14), (-20, 8), (-12, 14)] {
        let (wx, wz) = yard_at(x, z, out, along, across);
        let rect = Rect::new(wx, wz, wx + ww - 1, wz + wd - 1);
        if force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Blacksmith,
            rect,
            facing,
        )
        .is_some()
        {
            grow(rect.min_x, rect.min_z);
            grow(rect.max_x, rect.max_z);
            workshop = Some(());
            break;
        }
    }
    if workshop.is_none() {
        let (cw, cd) = BuildingKind::Cottage.size();
        'cottage: for (along, across) in [(-18, 12), (-16, -14), (-20, 8), (-12, -12)] {
            let (wx, wz) = yard_at(x, z, out, along, across);
            for (ox, oz) in [
                (wx, wz),
                (wx - cw + 1, wz),
                (wx, wz - cd + 1),
                (wx - cw + 1, wz - cd + 1),
            ] {
                let rect = Rect::new(ox, oz, ox + cw - 1, oz + cd - 1);
                if force_lot(occ, grid, lots, seed, BuildingKind::Cottage, rect, facing).is_some() {
                    grow(rect.min_x, rect.min_z);
                    grow(rect.max_x, rect.max_z);
                    break 'cottage;
                }
            }
        }
    }
    if min_x > max_x {
        return;
    }
    scenes.push(Scene {
        kind: SceneKind::Shipyard,
        rect: Rect::new(min_x, min_z, max_x, max_z).inflate(3),
    });
}

fn yard_at(x: i32, z: i32, out: Dir, along: i32, across: i32) -> (i32, i32) {
    let side = match out {
        Dir::North | Dir::South => Dir::East,
        Dir::East | Dir::West => Dir::South,
    };
    (
        x + out.dx() * along + side.dx() * across,
        z + out.dz() * along + side.dz() * across,
    )
}

fn curtain_seaward(occ: &Occupancy, x: i32, z: i32, out: Dir, radius: i32) -> bool {
    for along in 1..=radius {
        for across in -6..=6 {
            let (sx, sz) = yard_at(x, z, out, along, across);
            let kind = occ.kind(sx, sz);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                )
            {
                return true;
            }
        }
    }
    false
}

fn boxed_by_walls(occ: &Occupancy, x: i32, z: i32, out: Dir) -> bool {
    let mut sides = 0;
    for dir in Dir::ALL {
        if dir == out {
            continue;
        }
        for step in 1..=14 {
            let kind = occ.kind(x + dir.dx() * step, z + dir.dz() * step);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                )
            {
                sides += 1;
                break;
            }
        }
    }
    sides >= 2
}

fn seaward_frontage(occ: &Occupancy, grid: &HeightGrid, x: i32, z: i32, out: Dir) -> i32 {
    let mut wet = 0;
    let mut wall = 0;
    for along in 1..=20 {
        for across in -12..=12 {
            let (sx, sz) = yard_at(x, z, out, along, across);
            let kind = occ.kind(sx, sz);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Breakwater
                )
            {
                wall += 1;
            } else if !grid.is_dry(sx, sz) {
                wet += 1;
            }
        }
    }
    wet - wall * 4
}

fn shipyard_fill(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    ox: i32,
    oz: i32,
    out: Dir,
    along0: i32,
    along1: i32,
    across0: i32,
    across1: i32,
    kind: CellKind,
    dry_only: bool,
    grow: &mut impl FnMut(i32, i32),
) {
    let a0 = along0.min(along1);
    let a1 = along0.max(along1);
    let c0 = across0.min(across1);
    let c1 = across0.max(across1);
    for along in a0..=a1 {
        for across in c0..=c1 {
            let (sx, sz) = yard_at(ox, oz, out, along, across);
            if !search.contains(sx, sz) {
                continue;
            }
            if dry_only && !grid.is_dry(sx, sz) {
                continue;
            }
            let here = occ.kind(sx, sz);
            if here.is_castle()
                || matches!(
                    here,
                    CellKind::Ship
                        | CellKind::Lighthouse
                        | CellKind::Breakwater
                        | CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                )
                || (!matches!(
                    kind,
                    CellKind::Slipway | CellKind::Crane | CellKind::Dock | CellKind::Boat
                ) && near_curtain(occ, sx, sz, 8))
            {
                continue;
            }
            if matches!(
                here,
                CellKind::Ropewalk
                    | CellKind::CutStone
                    | CellKind::Sawpit
                    | CellKind::Crane
                    | CellKind::Ship
            ) {
                continue;
            }
            if here == CellKind::Slipway && kind != CellKind::Crane {
                continue;
            }
            if !shipyard_claimable(here)
                && !matches!(
                    here,
                    CellKind::Quay | CellKind::Harbor | CellKind::Dock | CellKind::Green
                )
            {
                continue;
            }
            occ.set(sx, sz, kind, true);
            grow(sx, sz);
        }
    }
}

fn near_lighthouse(occ: &Occupancy, x: i32, z: i32, radius: i32) -> bool {
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            if occ.kind(x + dx, z + dz) == CellKind::Lighthouse {
                return true;
            }
        }
    }
    false
}

fn near_curtain(occ: &Occupancy, x: i32, z: i32, radius: i32) -> bool {
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            let kind = occ.kind(x + dx, z + dz);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                )
            {
                return true;
            }
        }
    }
    false
}

fn near_castle(occ: &Occupancy, x: i32, z: i32, radius: i32) -> bool {
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            if occ.kind(x + dx, z + dz).is_castle() {
                return true;
            }
        }
    }
    false
}

fn yard_touches_castle(occ: &Occupancy, x: i32, z: i32, out: Dir) -> bool {
    for along in -16..=20 {
        for across in -10..=12 {
            let (sx, sz) = yard_at(x, z, out, along, across);
            if near_castle(occ, sx, sz, 8) {
                return true;
            }
        }
    }
    false
}

fn shipyard_claimable(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Farm
            | CellKind::FarmEdge
            | CellKind::Plaza
            | CellKind::Hedge
            | CellKind::Eave
            | CellKind::Road
            | CellKind::Harbor
            | CellKind::Dock
            | CellKind::Quay
            | CellKind::Slipway
            | CellKind::Sawpit
    )
}

fn harbour_focus_rect(occ: &Occupancy, docks: Rect) -> Rect {
    // Frame the fleet, not the inner-wall quay strip (that bbox swallows the town).
    let hull = blob_in(occ, docks, CellKind::Ship);
    let crane = blob_in(occ, docks, CellKind::Crane);
    let dock = blob_in(occ, docks, CellKind::Dock);
    let shore = hull.or(crane).or(dock).unwrap_or(docks);
    let mut rect = shore.inflate(14);
    if let Some(h) = hull {
        rect = Rect::new(
            rect.min_x.min(h.min_x - 6),
            rect.min_z.min(h.min_z - 6),
            rect.max_x.max(h.max_x + 6),
            rect.max_z.max(h.max_z + 6),
        );
    }
    let (sx, sz) = shore.center();
    if rect.width() > 64 {
        rect = Rect::new(sx - 32, rect.min_z, sx + 31, rect.max_z);
    }
    if rect.depth() > 64 {
        rect = Rect::new(rect.min_x, sz - 32, rect.max_x, sz + 31);
    }
    Rect::new(
        rect.min_x.max(occ.bounds.min_x),
        rect.min_z.max(occ.bounds.min_z),
        rect.max_x.min(occ.bounds.max_x),
        rect.max_z.min(occ.bounds.max_z),
    )
}

fn blob_in(occ: &Occupancy, bounds: Rect, kind: CellKind) -> Option<Rect> {
    let mut found: Option<Rect> = None;
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if occ.kind(x, z) != kind {
                continue;
            }
            found = Some(found.map_or_else(
                || Rect::new(x, z, x, z),
                |rect| {
                    Rect::new(
                        rect.min_x.min(x),
                        rect.min_z.min(z),
                        rect.max_x.max(x),
                        rect.max_z.max(z),
                    )
                },
            ));
        }
    }
    found
}

/// Remap leftover Empty around lots, the market crop and the walled town so
/// Features trees cannot sit against roofs.
pub fn paint_tree_keepout(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &[Lot],
    market: Rect,
    town: Rect,
) {
    let mut pads = vec![market.inflate(16), town.inflate(TOWN_TREE_MARGIN)];
    for lot in lots {
        if matches!(lot.kind, BuildingKind::Stall) {
            continue;
        }
        pads.push(lot.rect.inflate(BUILDING_TREE_MARGIN));
    }
    for pad in pads {
        for z in pad.min_z..=pad.max_z {
            for x in pad.min_x..=pad.max_x {
                if !occ.bounds.contains(x, z) {
                    continue;
                }
                let kind = occ.kind(x, z);
                if !grid.is_dry(x, z) {
                    if matches!(
                        kind,
                        CellKind::Empty
                            | CellKind::Green
                            | CellKind::Farm
                            | CellKind::FarmEdge
                            | CellKind::Orchard
                            | CellKind::Pasture
                    ) {
                        occ.set(x, z, CellKind::Harbor, true);
                    }
                    continue;
                }
                if kind == CellKind::Empty {
                    occ.set(x, z, CellKind::Green, false);
                }
            }
        }
    }
}

/// Remap leftover Empty columns in every scene yard so Features trees and
/// lily pads cannot survive the stamper.
pub fn paint_scene_yards(occ: &mut Occupancy, grid: &HeightGrid, scenes: &[Scene]) {
    for scene in scenes {
        let pad = scene.rect.inflate(scene_tree_margin(scene.kind));
        for z in pad.min_z..=pad.max_z {
            for x in pad.min_x..=pad.max_x {
                if !occ.bounds.contains(x, z) {
                    continue;
                }
                let kind = occ.kind(x, z);
                if !grid.is_dry(x, z) {
                    if matches!(
                        kind,
                        CellKind::Empty
                            | CellKind::Green
                            | CellKind::Farm
                            | CellKind::FarmEdge
                            | CellKind::Orchard
                            | CellKind::Pasture
                            | CellKind::Plaza
                            | CellKind::Market
                            | CellKind::Hedge
                            | CellKind::Eave
                    ) {
                        occ.set(x, z, CellKind::Harbor, true);
                    }
                    continue;
                }
                if kind != CellKind::Empty {
                    continue;
                }
                let fill = if scene.kind == SceneKind::Plaza {
                    CellKind::Plaza
                } else {
                    CellKind::Green
                };
                occ.set(x, z, fill, false);
            }
        }
    }
}

fn harbour_may_overwrite(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Farm
            | CellKind::FarmEdge
            | CellKind::Plaza
            | CellKind::Hedge
            | CellKind::Eave
            | CellKind::Road
            | CellKind::Market
            | CellKind::Harbor
            | CellKind::Dock
            | CellKind::Quay
            | CellKind::Crane
    )
}

fn hull_keep(occ: &Occupancy, x: i32, z: i32) -> bool {
    for dz in -1..=1 {
        for dx in -1..=1 {
            if matches!(occ.kind(x + dx, z + dz), CellKind::Ship | CellKind::Boat) {
                return true;
            }
        }
    }
    false
}

fn harbour_out(occ: &Occupancy, grid: &HeightGrid, x: i32, z: i32) -> Option<Dir> {
    Dir::ALL
        .iter()
        .copied()
        .find(|dir| wet_berth(occ, grid, x + dir.dx(), z + dir.dz()))
}

fn harbour_open_dir(occ: &Occupancy, grid: &HeightGrid, x: i32, z: i32) -> Option<Dir> {
    let mut best = None;
    let mut best_n = 0;
    for dir in Dir::ALL {
        let mut n = 0;
        for step in 1..=16 {
            if !wet_berth(occ, grid, x + dir.dx() * step, z + dir.dz() * step) {
                break;
            }
            n += 1;
        }
        if n > best_n {
            best_n = n;
            best = Some(dir);
        }
    }
    best.filter(|_| best_n >= 8)
}

fn wet_berth(occ: &Occupancy, grid: &HeightGrid, x: i32, z: i32) -> bool {
    occ.bounds.contains(x, z)
        && !grid.is_dry(x, z)
        && matches!(
            occ.kind(x, z),
            CellKind::Harbor
                | CellKind::Dock
                | CellKind::Empty
                | CellKind::Quay
                | CellKind::Green
                | CellKind::Breakwater
                | CellKind::CityDitch
                | CellKind::WindSail
                | CellKind::Bridge
        )
}

fn quay_claimable(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Plaza
            | CellKind::Road
            | CellKind::Farm
            | CellKind::FarmEdge
            | CellKind::Hedge
            | CellKind::Eave
            | CellKind::Market
            | CellKind::Building
    )
}

fn watchtower_keep(scenes: &[Scene], x: i32, z: i32) -> bool {
    scenes
        .iter()
        .any(|scene| scene.kind == SceneKind::Watchtower && scene.rect.inflate(1).contains(x, z))
}

fn crane_keep(scenes: &[Scene], x: i32, z: i32) -> bool {
    watchtower_keep(scenes, x, z)
}

fn quay_claimable_at(occ: &Occupancy, scenes: &[Scene], x: i32, z: i32) -> bool {
    !watchtower_keep(scenes, x, z) && quay_claimable(occ.kind(x, z))
}

fn claim_quay_cell(occ: &mut Occupancy, lots: &mut Vec<Lot>, x: i32, z: i32) {
    if lots.iter().any(|lot| {
        lot.rect.contains(x, z)
            && (matches!(lot.kind, BuildingKind::Watchtower | BuildingKind::Watermill)
                || lot_is_crossing_gatehouse(occ, lot))
    }) {
        return;
    }
    if occ.kind(x, z) == CellKind::Building {
        evict_lots_from(occ, lots, Rect::new(x, z, x, z));
    }
    occ.set(x, z, CellKind::Quay, true);
}

fn seaward_dir(occ: &Occupancy, grid: &HeightGrid, x: i32, z: i32) -> Option<Dir> {
    Dir::ALL.iter().copied().find(|dir| {
        for step in 1..=12 {
            let bx = x + dir.dx() * step;
            let bz = z + dir.dz() * step;
            if matches!(
                occ.kind(bx, bz),
                CellKind::Harbor
                    | CellKind::Dock
                    | CellKind::Breakwater
                    | CellKind::Ship
                    | CellKind::Boat
            ) || !grid.is_dry(bx, bz)
            {
                return true;
            }
            if !matches!(
                occ.kind(bx, bz),
                CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Quay
                    | CellKind::Crane
                    | CellKind::Empty
                    | CellKind::Green
                    | CellKind::Plaza
                    | CellKind::Road
                    | CellKind::Eave
                    | CellKind::Hedge
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Market
                    | CellKind::CityDitch
            ) {
                return false;
            }
        }
        false
    })
}

/// Stone quay following the dry shoreline around the harbour, not a
/// flattened apron. Two cells deep inland from the water's edge.
fn paint_shoreline_quay(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    search: Rect,
    docks: &[(i32, i32)],
    scenes: &[Scene],
) {
    if docks.is_empty() {
        return;
    }
    let mut near = Vec::new();
    for &(dx, dz) in docks {
        near.push((dx, dz));
    }
    let mut marked = Vec::new();
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if !grid.is_dry(x, z) {
                continue;
            }
            if !quay_claimable_at(occ, scenes, x, z) && occ.kind(x, z) != CellKind::Quay {
                continue;
            }
            if !near
                .iter()
                .any(|&(dx, dz)| (x - dx).abs().max((z - dz).abs()) <= 22)
            {
                continue;
            }
            let wet = Dir::ALL.iter().any(|dir| {
                let nx = x + dir.dx();
                let nz = z + dir.dz();
                !grid.is_dry(nx, nz)
                    || matches!(
                        occ.kind(nx, nz),
                        CellKind::Harbor | CellKind::Dock | CellKind::Boat | CellKind::Ship
                    )
            });
            if !wet {
                continue;
            }
            marked.push((x, z));
        }
    }
    for (x, z) in marked {
        if quay_claimable_at(occ, scenes, x, z) || occ.kind(x, z) == CellKind::Quay {
            claim_quay_cell(occ, lots, x, z);
        }
        if let Some(out) = harbour_out(occ, grid, x, z) {
            let inland = out.opposite();
            let ix = x + inland.dx();
            let iz = z + inland.dz();
            if search.contains(ix, iz)
                && grid.is_dry(ix, iz)
                && (quay_claimable_at(occ, scenes, ix, iz) || occ.kind(ix, iz) == CellKind::Quay)
            {
                claim_quay_cell(occ, lots, ix, iz);
            }
        }
    }
}

/// Quay on the inner face of a coastal sea wall so the fish market sits
/// inside the curtain, not out on the mole.
fn paint_inner_sea_quay(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    town: Rect,
    scenes: &[Scene],
) {
    let pad = town.inflate(2);
    let mut marked = Vec::new();
    for z in pad.min_z..=pad.max_z {
        for x in pad.min_x..=pad.max_x {
            if !occ.bounds.contains(x, z) || !grid.is_dry(x, z) {
                continue;
            }
            if !quay_claimable_at(occ, scenes, x, z) {
                continue;
            }
            let Some(out) = seaward_dir(occ, grid, x, z) else {
                continue;
            };
            marked.push((x, z, out));
        }
    }
    for (x, z, out) in marked {
        claim_quay_cell(occ, lots, x, z);
        let inland = out.opposite();
        for step in 1..=2 {
            let ix = x + inland.dx() * step;
            let iz = z + inland.dz() * step;
            if !occ.bounds.contains(ix, iz) || !grid.is_dry(ix, iz) {
                continue;
            }
            if quay_claimable_at(occ, scenes, ix, iz) || occ.kind(ix, iz) == CellKind::Quay {
                claim_quay_cell(occ, lots, ix, iz);
            }
        }
    }
}

fn berth_on_large_water(occ: &Occupancy, grid: &HeightGrid, search: Rect, x: i32, z: i32) -> bool {
    harbour_out(occ, grid, x, z)
        .is_some_and(|dir| water_body_ok(grid, search, x + dir.dx(), z + dir.dz()))
}

fn claim_large_water_docks(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    harbors: &[(i32, i32)],
    docks: &mut Vec<(i32, i32)>,
) {
    for &(x, z) in harbors {
        if !Dir::ALL
            .iter()
            .any(|dir| grid.is_dry(x + dir.dx(), z + dir.dz()))
        {
            continue;
        }
        if !berth_on_large_water(occ, grid, search, x, z) {
            continue;
        }
        occ.set(x, z, CellKind::Dock, true);
        docks.push((x, z));
        if docks.len() >= 8 {
            break;
        }
    }
}

/// Coast (wet flood hits the hinterland edge) or a lake at least 40×40 with
/// depth ≥ 3. Small inland pools (seed 42) fail this.
pub(crate) fn water_body_ok(grid: &HeightGrid, search: Rect, x: i32, z: i32) -> bool {
    const CAP: usize = 2_400;
    if grid.is_dry(x, z) {
        return false;
    }
    let mut seen = std::collections::HashSet::new();
    let mut q = std::collections::VecDeque::new();
    q.push_back((x, z));
    seen.insert((x, z));
    let mut min_x = x;
    let mut max_x = x;
    let mut min_z = z;
    let mut max_z = z;
    let mut deep = 0i32;
    while let Some((cx, cz)) = q.pop_front() {
        min_x = min_x.min(cx);
        max_x = max_x.max(cx);
        min_z = min_z.min(cz);
        max_z = max_z.max(cz);
        if grid.water_depth(cx, cz) >= 3 {
            deep += 1;
        }
        if seen.len() >= CAP {
            break;
        }
        for dir in Dir::ALL {
            let nx = cx + dir.dx();
            let nz = cz + dir.dz();
            if !search.contains(nx, nz) {
                continue;
            }
            if grid.is_dry(nx, nz) || !seen.insert((nx, nz)) {
                continue;
            }
            q.push_back((nx, nz));
        }
    }
    if deep < 3 {
        return false;
    }
    // Ocean / open coast fills the flood cap. Inland water must be a real
    // lake (40×40 and well filled), not a stream or a farm pond.
    if seen.len() >= CAP {
        return true;
    }
    let width = max_x - min_x + 1;
    let depth = max_z - min_z + 1;
    width >= 40 && depth >= 40 && seen.len() >= 800
}

fn hull_rect(sx: i32, sz: i32, dir: Dir, len: i32, beam: i32) -> Rect {
    let along_x = dir == Dir::East || dir == Dir::West;
    let hl = (len - 1) / 2;
    let hb = (beam - 1) / 2;
    if along_x {
        Rect::new(sx - hl, sz - hb, sx + hl, sz + hb)
    } else {
        Rect::new(sx - hb, sz - hl, sx + hb, sz + hl)
    }
}

fn hull_cells_ok(occ: &Occupancy, grid: &HeightGrid, search: Rect, hull: Rect, cog: bool) -> bool {
    let (hx, hz) = hull.center();
    if !water_body_ok(grid, search, hx, hz) {
        return false;
    }
    let mut deep = 0;
    for z in hull.min_z..=hull.max_z {
        for x in hull.min_x..=hull.max_x {
            if !search.contains(x, z) {
                return false;
            }
            if grid.is_dry(x, z) {
                return false;
            }
            if grid.water_depth(x, z) >= 3 {
                deep += 1;
            }
            let kind = occ.kind(x, z);
            // Skiffs must not punch holes in the cog; stacked boats leave
            // floating hull fragments.
            if matches!(kind, CellKind::Ship | CellKind::Boat) && (!cog || kind == CellKind::Boat) {
                return false;
            }
            // Water occupancy is a keep-out soup (ditch, mill sails, gorge
            // channel). Only refuse solid lots and curtain so the cog still
            // berths on a painted coast.
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Lighthouse
                        | CellKind::Crane
                )
            {
                return false;
            }
        }
    }
    deep >= 3
}

fn place_hull(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    sx: i32,
    sz: i32,
    dir: Dir,
    cog: bool,
) -> bool {
    let hull = if cog {
        hull_rect(sx, sz, dir, COG_LEN, COG_BEAM)
    } else {
        hull_rect(sx, sz, dir, 5, 3)
    };
    if !hull_cells_ok(occ, grid, search, hull, cog) {
        return false;
    }
    if cog {
        occ.fill(hull, CellKind::Ship, true);
    } else {
        occ.fill(hull, CellKind::Boat, true);
    }
    true
}

fn place_harbour_cog(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    docks: &[(i32, i32)],
) -> bool {
    let mut best: Option<(Rect, i32)> = None;
    for &(x, z) in docks {
        let Some(dir) = harbour_out(occ, grid, x, z) else {
            continue;
        };
        let side = match dir {
            Dir::North | Dir::South => Dir::East,
            Dir::East | Dir::West => Dir::South,
        };
        for step in 5..=14 {
            for offset in [0, 2, -2, 3, -3, 4, -4] {
                let sx = x + dir.dx() * step + side.dx() * offset;
                let sz = z + dir.dz() * step + side.dz() * offset;
                for &(len, beam) in &[(COG_LEN, COG_BEAM), (COG_LEN, 5), (15, 5), (15, 3)] {
                    let hull = hull_rect(sx, sz, dir, len, beam);
                    if !hull_cells_ok(occ, grid, search, hull, true) {
                        continue;
                    }
                    let mut score = 0;
                    for hz in hull.min_z..=hull.max_z {
                        for hx in hull.min_x..=hull.max_x {
                            score += grid.water_depth(hx, hz);
                        }
                    }
                    score += hull.width() * hull.depth();
                    if best.is_none_or(|(_, s)| score > s) {
                        best = Some((hull, score));
                    }
                }
            }
        }
    }
    if let Some((hull, _)) = best {
        occ.fill(hull, CellKind::Ship, true);
        return true;
    }
    force_harbour_cog(occ, grid, search, docks)
}

fn force_harbour_cog(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    docks: &[(i32, i32)],
) -> bool {
    for &(x, z) in docks {
        let Some(dir) = harbour_out(occ, grid, x, z) else {
            continue;
        };
        let side = match dir {
            Dir::North | Dir::South => Dir::East,
            Dir::East | Dir::West => Dir::South,
        };
        let sx = x + dir.dx() * 9 + side.dx() * 3;
        let sz = z + dir.dz() * 9 + side.dz() * 3;
        let hull = hull_rect(sx, sz, dir, COG_LEN, COG_BEAM);
        let mut wet = 0;
        let mut cells = 0;
        for hz in hull.min_z..=hull.max_z {
            for hx in hull.min_x..=hull.max_x {
                if !search.contains(hx, hz) {
                    continue;
                }
                cells += 1;
                if !grid.is_dry(hx, hz) {
                    wet += 1;
                    if matches!(
                        occ.kind(hx, hz),
                        CellKind::Empty
                            | CellKind::Green
                            | CellKind::Harbor
                            | CellKind::Dock
                            | CellKind::Quay
                            | CellKind::Boat
                            | CellKind::WindSail
                            | CellKind::FieldWall
                            | CellKind::Hedge
                    ) {
                        occ.set(hx, hz, CellKind::Harbor, true);
                    }
                }
            }
        }
        if wet >= (cells * 3) / 4 && wet >= 30 && hull_cells_ok(occ, grid, search, hull, true) {
            occ.fill(hull, CellKind::Ship, true);
            return true;
        }
    }
    false
}

fn paint_harbour_quay(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    search: Rect,
    docks: &[(i32, i32)],
    scenes: &[Scene],
) {
    for &(x, z) in docks {
        for dir in Dir::ALL {
            for step in 1..=8 {
                let nx = x + dir.dx() * step;
                let nz = z + dir.dz() * step;
                if !search.contains(nx, nz) {
                    continue;
                }
                if grid.is_dry(nx, nz) && quay_claimable_at(occ, scenes, nx, nz) {
                    claim_quay_cell(occ, lots, nx, nz);
                    for thick in 1..=2 {
                        for side in Dir::ALL {
                            let sx = nx + side.dx() * thick;
                            let sz = nz + side.dz() * thick;
                            if search.contains(sx, sz)
                                && grid.is_dry(sx, sz)
                                && quay_claimable_at(occ, scenes, sx, sz)
                            {
                                claim_quay_cell(occ, lots, sx, sz);
                            }
                        }
                    }
                }
            }
        }
    }
}

fn paint_harbour_cranes(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    docks: &[(i32, i32)],
    scenes: &[Scene],
) {
    let mut quay = Vec::new();
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if occ.kind(x, z) == CellKind::Quay && grid.is_dry(x, z) {
                quay.push((x, z));
            }
        }
    }
    let mut cranes = 0;
    let mut crane_at: Vec<(i32, i32)> = Vec::new();
    for &(x, z) in &quay {
        if cranes >= 4 {
            break;
        }
        if crane_at
            .iter()
            .any(|&(cx, cz)| (x - cx).abs().max((z - cz).abs()) < 8)
        {
            continue;
        }
        let Some(out) = harbour_out(occ, grid, x, z) else {
            continue;
        };
        for dz in -1..=1 {
            for dx in -1..=1 {
                let px = x + dx;
                let pz = z + dz;
                if search.contains(px, pz)
                    && grid.is_dry(px, pz)
                    && !crane_keep(scenes, px, pz)
                    && !hull_keep(occ, px, pz)
                    && harbour_may_overwrite(occ.kind(px, pz))
                {
                    occ.set(px, pz, CellKind::Crane, true);
                }
            }
        }
        for boom in 1..=4 {
            let bx = x + out.dx() * boom;
            let bz = z + out.dz() * boom;
            if !search.contains(bx, bz)
                || crane_keep(scenes, bx, bz)
                || hull_keep(occ, bx, bz)
                || !harbour_may_overwrite(occ.kind(bx, bz))
            {
                break;
            }
            occ.set(bx, bz, CellKind::Crane, true);
        }
        crane_at.push((x, z));
        cranes += 1;
    }
    if cranes < 2 {
        for &(x, z) in docks {
            if cranes >= 3 {
                break;
            }
            let Some(out) = harbour_out(occ, grid, x, z) else {
                continue;
            };
            let inland = out.opposite();
            let cx = x + inland.dx() * 2;
            let cz = z + inland.dz() * 2;
            if !search.contains(cx, cz) || !grid.is_dry(cx, cz) {
                continue;
            }
            if crane_at
                .iter()
                .any(|&(ax, az)| (cx - ax).abs().max((cz - az).abs()) < 8)
            {
                continue;
            }
            if !harbour_may_overwrite(occ.kind(cx, cz))
                && occ.kind(cx, cz) != CellKind::Quay
                && occ.kind(cx, cz) != CellKind::Crane
            {
                continue;
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let px = cx + dx;
                    let pz = cz + dz;
                    if search.contains(px, pz)
                        && grid.is_dry(px, pz)
                        && !crane_keep(scenes, px, pz)
                        && !hull_keep(occ, px, pz)
                        && (harbour_may_overwrite(occ.kind(px, pz))
                            || occ.kind(px, pz) == CellKind::Quay)
                    {
                        occ.set(px, pz, CellKind::Crane, true);
                    }
                }
            }
            for boom in 1..=4 {
                let bx = cx + out.dx() * boom;
                let bz = cz + out.dz() * boom;
                if !search.contains(bx, bz)
                    || crane_keep(scenes, bx, bz)
                    || hull_keep(occ, bx, bz)
                    || !(harbour_may_overwrite(occ.kind(bx, bz))
                        || occ.kind(bx, bz) == CellKind::Quay)
                {
                    break;
                }
                occ.set(bx, bz, CellKind::Crane, true);
            }
            crane_at.push((cx, cz));
            cranes += 1;
        }
    }
    if cranes < 4 && !quay.is_empty() {
        let picks = [0, quay.len() / 2, quay.len() - 1];
        for &idx in &picks {
            if cranes >= 4 {
                break;
            }
            let (x, z) = quay[idx];
            if !grid.is_dry(x, z) || occ.kind(x, z) == CellKind::Crane {
                continue;
            }
            for dz in -1..=1 {
                for dx in -1..=1 {
                    let px = x + dx;
                    let pz = z + dz;
                    if search.contains(px, pz)
                        && grid.is_dry(px, pz)
                        && !crane_keep(scenes, px, pz)
                        && !hull_keep(occ, px, pz)
                        && (harbour_may_overwrite(occ.kind(px, pz))
                            || occ.kind(px, pz) == CellKind::Quay)
                    {
                        occ.set(px, pz, CellKind::Crane, true);
                    }
                }
            }
            crane_at.push((x, z));
            cranes += 1;
        }
    }
    if cranes == 0
        && let Some(&(x, z)) = quay.first()
    {
        if !crane_keep(scenes, x, z)
            && !hull_keep(occ, x, z)
            && harbour_may_overwrite(occ.kind(x, z))
        {
            occ.set(x, z, CellKind::Crane, true);
        }
        for dz in -1..=1 {
            for dx in -1..=1 {
                if search.contains(x + dx, z + dz)
                    && !crane_keep(scenes, x + dx, z + dz)
                    && !hull_keep(occ, x + dx, z + dz)
                    && harbour_may_overwrite(occ.kind(x + dx, z + dz))
                {
                    occ.set(x + dx, z + dz, CellKind::Crane, true);
                }
            }
        }
    }
}

fn paint_breakwater(occ: &mut Occupancy, grid: &HeightGrid, search: Rect, docks: &[(i32, i32)]) {
    for &(x, z) in docks {
        let Some(out) = harbour_open_dir(occ, grid, x, z).or_else(|| harbour_out(occ, grid, x, z))
        else {
            continue;
        };
        let along = match out {
            Dir::North | Dir::South => Dir::East,
            Dir::East | Dir::West => Dir::South,
        };
        let ox = x + out.dx() * 10;
        let oz = z + out.dz() * 10;
        let mut painted = 0;
        for t in -14..=14 {
            for thick in 0..=2 {
                let bx = ox + along.dx() * t + out.dx() * thick;
                let bz = oz + along.dz() * t + out.dz() * thick;
                if !search.contains(bx, bz) || grid.is_dry(bx, bz) {
                    continue;
                }
                if matches!(
                    occ.kind(bx, bz),
                    CellKind::Empty
                        | CellKind::Harbor
                        | CellKind::Green
                        | CellKind::Dock
                        | CellKind::Boat
                        | CellKind::Road
                        | CellKind::Bridge
                        | CellKind::Plaza
                        | CellKind::Farm
                        | CellKind::FarmEdge
                ) {
                    occ.set(bx, bz, CellKind::Breakwater, true);
                    painted += 1;
                }
            }
        }
        if painted >= 8 {
            return;
        }
    }
}

fn force_harbour_boat(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    docks: &[(i32, i32)],
) -> bool {
    for &(x, z) in docks {
        let Some(dir) = harbour_out(occ, grid, x, z) else {
            continue;
        };
        let side = match dir {
            Dir::North | Dir::South => Dir::East,
            Dir::East | Dir::West => Dir::South,
        };
        for step in 3..=8 {
            for offset in [2, -2, 4, -4, 6] {
                let bx = x + dir.dx() * step + side.dx() * offset;
                let bz = z + dir.dz() * step + side.dz() * offset;
                if place_hull(occ, grid, search, bx, bz, dir, false) {
                    return true;
                }
            }
        }
    }
    false
}

/// Maypole, market cross and pillory on the civic square.
pub(crate) fn paint_festival(
    occ: &mut Occupancy,
    lots: &mut Vec<Lot>,
    market: Rect,
    scenes: &mut Vec<Scene>,
) {
    let (cx, cz) = market.center();
    let mut well = (cx, cz);
    'find: for z in market.min_z..=market.max_z {
        for x in market.min_x..=market.max_x {
            if occ.kind(x, z) == CellKind::Well {
                well = (x, z);
                break 'find;
            }
        }
    }
    let candidates = [
        (
            CellKind::Maypole,
            [
                Rect::new(well.0 + 5, well.1 - 1, well.0 + 7, well.1 + 1),
                Rect::new(well.0 - 1, well.1 + 5, well.0 + 1, well.1 + 7),
                Rect::new(cx + 4, cz + 4, cx + 6, cz + 6),
            ],
        ),
        (
            CellKind::MarketCross,
            [
                Rect::new(well.0 - 7, well.1 - 1, well.0 - 5, well.1 + 1),
                Rect::new(well.0 - 1, well.1 - 7, well.0 + 1, well.1 - 5),
                Rect::new(cx - 6, cz + 4, cx - 4, cz + 6),
            ],
        ),
        (
            CellKind::Pillory,
            [
                Rect::new(well.0 - 1, well.1 + 5, well.0 + 1, well.1 + 6),
                Rect::new(well.0 + 5, well.1 + 4, well.0 + 6, well.1 + 5),
                Rect::new(cx + 4, cz - 6, cx + 6, cz - 4),
            ],
        ),
    ];
    let mut painted = 0;
    for (kind, pads) in candidates {
        if let Some(pad) = pads
            .into_iter()
            .find(|pad| festival_pad_ok(occ, lots, market, *pad))
        {
            evict_festival_stalls(occ, lots, pad);
            occ.fill(pad, kind, true);
            painted += 1;
        }
    }
    if painted > 0 {
        scenes.push(Scene {
            kind: SceneKind::Festival,
            rect: market,
        });
    }
}

fn festival_pad_ok(occ: &Occupancy, lots: &[Lot], market: Rect, pad: Rect) -> bool {
    if !market.contains(pad.min_x, pad.min_z) || !market.contains(pad.max_x, pad.max_z) {
        return false;
    }
    for z in pad.min_z..=pad.max_z {
        for x in pad.min_x..=pad.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::Well
                    | CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Maypole
                    | CellKind::MarketCross
                    | CellKind::Pillory
            ) || occ.kind(x, z).is_castle()
            {
                return false;
            }
            if lots
                .iter()
                .any(|lot| lot.rect.contains(x, z) && lot.kind != BuildingKind::Stall)
            {
                return false;
            }
        }
    }
    true
}

fn evict_festival_stalls(occ: &mut Occupancy, lots: &mut Vec<Lot>, pad: Rect) {
    let ids: Vec<u16> = lots
        .iter()
        .filter(|lot| lot.rect.intersects(pad) && lot.kind == BuildingKind::Stall)
        .map(|lot| lot.id)
        .collect();
    lots.retain(|lot| !ids.contains(&lot.id));
    for z in pad.min_z..=pad.max_z {
        for x in pad.min_x..=pad.max_x {
            if occ.kind(x, z) == CellKind::Building {
                occ.set(x, z, CellKind::Plaza, true);
            }
        }
    }
}

/// Stalls and a paved market on the quay inside the sea wall.
pub fn paint_fish_market(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    _town: Rect,
) {
    let mut berths = Vec::new();
    for z in occ.bounds.min_z..=occ.bounds.max_z {
        for x in occ.bounds.min_x..=occ.bounds.max_x {
            if !grid.is_dry(x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Quay | CellKind::Crane | CellKind::Dock
            ) {
                berths.push((x, z));
            }
        }
    }
    let mut stalls = 0;
    let mut placed: Vec<Rect> = Vec::new();
    for &(x, z) in &berths {
        if stalls >= 6 {
            break;
        }
        let facing = seaward_dir(occ, grid, x, z)
            .or_else(|| harbour_out(occ, grid, x, z))
            .unwrap_or(Dir::West);
        let dirs = [
            facing.opposite(),
            Dir::North,
            Dir::South,
            Dir::East,
            Dir::West,
        ];
        for dir in dirs {
            if stalls >= 6 {
                break;
            }
            for step in 1..=4 {
                let cx = x + dir.dx() * step;
                let cz = z + dir.dz() * step;
                let rect = Rect::new(cx, cz, cx + 2, cz + 2);
                if placed.iter().any(|p| p.inflate(4).intersects(rect)) {
                    continue;
                }
                if place_fish_stall(occ, grid, lots, seed, rect, facing) {
                    placed.push(rect);
                    stalls += 1;
                    break;
                }
            }
        }
    }
}

fn place_fish_stall(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    rect: Rect,
    facing: Dir,
) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    if !grid.rect_is_dry(rect) {
        return false;
    }
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            let kind = occ.kind(x, z);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Well
                        | CellKind::Fountain
                        | CellKind::Ship
                        | CellKind::Boat
                        | CellKind::Quay
                        | CellKind::Crane
                        | CellKind::CityDitch
                        | CellKind::Breakwater
                        | CellKind::Lighthouse
                        | CellKind::CathedralNave
                        | CellKind::CathedralTransept
                        | CellKind::CathedralChoir
                        | CellKind::CathedralTower
                        | CellKind::CathedralButtress
                        | CellKind::WindSail
                        | CellKind::WaterWheel
                )
            {
                return false;
            }
        }
    }
    evict_lots_from(occ, lots, rect);
    force_lot(occ, grid, lots, seed, BuildingKind::Stall, rect, facing).is_some()
}

fn paint_harbour_buildings(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
) {
    let mut warehouses = 0;
    let mut x = min_x - 6;
    while x <= max_x + 6 && warehouses < 3 {
        let mut z = min_z - 6;
        while z <= max_z + 6 && warehouses < 3 {
            let rect = Rect::new(x, z, x + 9, z + 7);
            z += 10;
            let mut pad_quay = false;
            let mut near_quay = false;
            for zz in rect.min_z.saturating_sub(5)..=rect.max_z + 5 {
                for xx in rect.min_x.saturating_sub(5)..=rect.max_x + 5 {
                    if occ.kind(xx, zz) != CellKind::Quay {
                        continue;
                    }
                    if rect.contains(xx, zz) {
                        pad_quay = true;
                    } else {
                        near_quay = true;
                    }
                }
            }
            if pad_quay || !near_quay {
                continue;
            }
            let placed = if warehouses == 0 {
                force_lot(occ, grid, lots, seed, BuildingKind::Barn, rect, Dir::South)
            } else {
                try_lot(occ, grid, lots, seed, BuildingKind::Barn, rect, Dir::South)
            };
            if placed.is_some() {
                warehouses += 1;
            }
        }
        x += 12;
    }
    let mut master = false;
    let mut mx = min_x - 2;
    while mx <= max_x + 2 && !master {
        let mut mz = min_z - 2;
        while mz <= max_z + 2 && !master {
            let rect = Rect::new(mx, mz, mx + 7, mz + 6);
            mz += 8;
            if town.intersects(rect) {
                continue;
            }
            let mut on_quay = false;
            for z in rect.min_z.saturating_sub(2)..=rect.max_z + 2 {
                for x in rect.min_x.saturating_sub(2)..=rect.max_x + 2 {
                    if occ.kind(x, z) == CellKind::Quay {
                        on_quay = true;
                    }
                }
            }
            if !on_quay {
                continue;
            }
            if force_lot(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Cottage,
                rect,
                Dir::South,
            )
            .is_some()
            {
                master = true;
            }
        }
        mx += 9;
    }
}

fn paint_harbour_fishing_huts(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
) {
    let (hw, hd) = (7, 6);
    let mut huts = 0;
    let mut x = min_x - 6;
    while x <= max_x + 6 && huts < 3 {
        let mut z = min_z - 6;
        while z <= max_z + 6 && huts < 3 {
            let rect = Rect::new(x, z, x + hw - 1, z + hd - 1);
            z += 8;
            let mut pad_quay = false;
            let mut near_quay = false;
            let mut on_water = false;
            for zz in rect.min_z.saturating_sub(4)..=rect.max_z + 4 {
                for xx in rect.min_x.saturating_sub(4)..=rect.max_x + 4 {
                    if matches!(
                        occ.kind(xx, zz),
                        CellKind::Harbor | CellKind::Boat | CellKind::Ship
                    ) || !grid.is_dry(xx, zz)
                    {
                        on_water = true;
                    }
                    if !matches!(
                        occ.kind(xx, zz),
                        CellKind::Quay | CellKind::Dock | CellKind::Crane
                    ) {
                        continue;
                    }
                    if rect.contains(xx, zz) {
                        pad_quay = true;
                    } else {
                        near_quay = true;
                    }
                }
            }
            if pad_quay || !near_quay || !on_water {
                continue;
            }
            if mill_sail_keepout(lots, rect) {
                continue;
            }
            evict_lots_from(occ, lots, rect);
            let placed = force_lot(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Cottage,
                rect,
                Dir::South,
            );
            if placed.is_some() {
                huts += 1;
            }
        }
        x += 10;
    }
    if huts == 0 {
        'pads: for z in min_z - 10..=max_z + 10 {
            for x in min_x - 10..=max_x + 10 {
                if !matches!(occ.kind(x, z), CellKind::Quay | CellKind::Dock) {
                    continue;
                }
                for dir in Dir::ALL {
                    let rect = Rect::new(
                        x + dir.dx() * 4 - hw / 2,
                        z + dir.dz() * 4 - hd / 2,
                        x + dir.dx() * 4 - hw / 2 + hw - 1,
                        z + dir.dz() * 4 - hd / 2 + hd - 1,
                    );
                    if !grid.rect_is_poi_buildable(rect) {
                        continue;
                    }
                    evict_lots_from(occ, lots, rect);
                    if force_lot(
                        occ,
                        grid,
                        lots,
                        seed,
                        BuildingKind::Cottage,
                        rect,
                        dir.opposite(),
                    )
                    .is_some()
                    {
                        break 'pads;
                    }
                }
            }
        }
    }
}

fn paint_lighthouse(occ: &mut Occupancy, search: Rect) {
    let ship = blob_in(occ, search, CellKind::Ship);
    let quay = blob_in(occ, search, CellKind::Quay);
    let (sx, sz) = ship.or(quay).map_or_else(|| search.center(), Rect::center);
    let (qx, qz) = quay.map_or((sx, sz), Rect::center);
    let keep_off_ship = ship.map(|rect| rect.inflate(12));
    let keep_off_quay = quay.map(|rect| rect.inflate(8));
    let mut best_break: Option<(i32, i32, i32)> = None;
    let mut best_water: Option<(i32, i32, i32)> = None;
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            let kind = occ.kind(x, z);
            if !matches!(kind, CellKind::Breakwater | CellKind::Harbor) {
                continue;
            }
            if keep_off_ship.is_some_and(|rect| rect.contains(x, z)) {
                continue;
            }
            if keep_off_quay.is_some_and(|rect| rect.contains(x, z)) {
                continue;
            }
            let score = (x - sx).abs() + (z - sz).abs() + (x - qx).abs() + (z - qz).abs();
            if kind == CellKind::Breakwater && best_break.is_none_or(|(_, _, best)| score > best) {
                best_break = Some((x, z, score));
            }
            if kind == CellKind::Harbor && best_water.is_none_or(|(_, _, best)| score > best) {
                best_water = Some((x, z, score));
            }
        }
    }
    let Some((lx, lz, _)) = best_break.or(best_water) else {
        return;
    };
    for oz in -2i32..=2 {
        for ox in -2i32..=2 {
            if ox.abs() + oz.abs() > 3 {
                continue;
            }
            let x = lx + ox;
            let z = lz + oz;
            if !search.contains(x, z) {
                continue;
            }
            let kind = occ.kind(x, z);
            if matches!(
                kind,
                CellKind::Ship
                    | CellKind::Boat
                    | CellKind::Quay
                    | CellKind::Building
                    | CellKind::Crane
                    | CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
            ) {
                continue;
            }
            // Keep the mole; only the tip cell of breakwater becomes the shaft.
            if kind == CellKind::Breakwater && (ox != 0 || oz != 0) {
                continue;
            }
            occ.set(x, z, CellKind::Lighthouse, true);
        }
    }
}

fn place_frontier(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    origin: TownPos,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let dir = frontier_dir(origin);
    let blocked = |yard: &Rect| landmark_blocked(scenes, yard.inflate(MIN_SETTLEMENT_GAP));
    let Some(yard) = find_frontier_site(occ, grid, search, town, keep_out, dir, rng)
        .filter(|yard| !blocked(yard))
        .or_else(|| {
            find_site(occ, grid, search, town, keep_out, 28, 22, false, rng)
                .filter(|yard| !blocked(yard))
        })
    else {
        return;
    };
    occ.fill(yard.inflate(SCENE_YARD_MARGIN), CellKind::Green, false);
    occ.fill(yard, CellKind::Green, true);
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if !yard.on_edge(x, z) {
                continue;
            }
            let mix = (x.wrapping_mul(13) + z.wrapping_mul(7)).unsigned_abs();
            let corner = yard.is_corner(x, z);
            if mix % 5 == 0 {
                occ.set(x, z, CellKind::Ruin, true);
                continue;
            }
            occ.set(
                x,
                z,
                if corner {
                    CellKind::TownTower
                } else if mix % 7 == 0 {
                    CellKind::Ruin
                } else {
                    CellKind::TownWall
                },
                true,
            );
        }
    }
    let houses = [
        Rect::new(
            yard.min_x + 3,
            yard.min_z + 3,
            yard.min_x + 9,
            yard.min_z + 8,
        ),
        Rect::new(
            yard.min_x + 12,
            yard.min_z + 4,
            yard.min_x + 18,
            yard.min_z + 9,
        ),
        Rect::new(
            yard.min_x + 4,
            yard.max_z - 9,
            yard.min_x + 11,
            yard.max_z - 4,
        ),
        Rect::new(
            yard.max_x - 10,
            yard.max_z - 10,
            yard.max_x - 4,
            yard.max_z - 4,
        ),
        Rect::new(
            yard.max_x - 12,
            yard.min_z + 11,
            yard.max_x - 5,
            yard.min_z + 16,
        ),
    ];
    for house in houses {
        if yard.contains(house.min_x, house.min_z) && yard.contains(house.max_x, house.max_z) {
            occ.fill(house, CellKind::Burnt, true);
        }
    }
    let (cx, cz) = yard.center();
    let trenches = [
        Rect::new(
            yard.min_x - 5,
            yard.min_z + 4,
            yard.min_x - 2,
            yard.max_z - 4,
        ),
        Rect::new(
            yard.max_x + 2,
            yard.min_z + 4,
            yard.max_x + 5,
            yard.max_z - 4,
        ),
        Rect::new(
            yard.min_x + 4,
            yard.min_z - 5,
            yard.max_x - 4,
            yard.min_z - 2,
        ),
        Rect::new(cx - 3, cz + 1, cx + 3, cz + 3),
    ];
    for trench in trenches {
        fill_green(occ, trench, CellKind::SiegeTrench);
    }
    let pits = [
        Rect::new(
            yard.min_x - 8,
            yard.min_z + 6,
            yard.min_x - 6,
            yard.min_z + 10,
        ),
        Rect::new(
            yard.max_x + 6,
            yard.max_z - 12,
            yard.max_x + 8,
            yard.max_z - 8,
        ),
    ];
    for pit in pits {
        fill_green(occ, pit, CellKind::SiegeTreb);
    }
    occ.set(cx, cz, CellKind::Fountain, true);
    scenes.push(Scene {
        kind: SceneKind::Frontier,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn frontier_dir(origin: TownPos) -> Dir {
    // Cardinal neighbours are always the other kingdom. Face east from
    // Alder (even cell sum) and west from Raven so the scar sits on the
    // border the war clock later marches.
    if origin.cell_x.wrapping_add(origin.cell_z).rem_euclid(2) == 0 {
        Dir::East
    } else {
        Dir::West
    }
}

fn paint_monastery_switchback(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    scenes: &[Scene],
) {
    let Some(abbey) = scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::Monastery)
    else {
        return;
    };
    let (tx, tz) = town.center();
    let (ax, az) = abbey.rect.center();
    let mut pts = vec![(tx, tz)];
    let legs = 6;
    for i in 1..=legs {
        let mx = tx + (ax - tx) * i / legs;
        let mz = tz + (az - tz) * i / legs;
        if i % 2 == 1 {
            pts.push((mx, pts.last().copied().unwrap_or((tx, tz)).1));
        } else {
            pts.push((pts.last().copied().unwrap_or((tx, tz)).0, mz));
        }
        pts.push((mx, mz));
    }
    pts.push((ax, az));
    let mut painted = Vec::new();
    for (i, window) in pts.windows(2).enumerate() {
        let (ax0, az0) = window[0];
        let (ax1, az1) = window[1];
        let along_x = (ax1 - ax0).abs() >= (az1 - az0).abs();
        let turn = i > 0 && i % 3 == 0;
        for (x, z) in bresenham(ax0, az0, ax1, az1) {
            if !occ.bounds.contains(x, z) {
                continue;
            }
            let extras = if along_x {
                [(0, 0), (0, 1)]
            } else {
                [(0, 0), (1, 0)]
            };
            for (dx, dz) in extras {
                let px = x + dx;
                let pz = z + dz;
                if !occ.bounds.contains(px, pz) {
                    continue;
                }
                if !matches!(
                    occ.kind(px, pz),
                    CellKind::Empty
                        | CellKind::Green
                        | CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Hedge
                        | CellKind::Pasture
                        | CellKind::Road
                        | CellKind::RoadStairN
                        | CellKind::RoadStairS
                        | CellKind::RoadStairE
                        | CellKind::RoadStairW
                ) {
                    continue;
                }
                let dh = (grid.height(px, pz) - grid.height(ax0, az0)).abs();
                let kind = if turn || dh >= 2 {
                    stair_toward(ax0, az0, ax1, az1)
                } else {
                    CellKind::Road
                };
                occ.set(px, pz, kind, true);
                painted.push((px, pz));
            }
            let shoulders = if along_x {
                [(0, -1), (0, 2)]
            } else {
                [(-1, 0), (2, 0)]
            };
            for (dx, dz) in shoulders {
                let sx = x + dx;
                let sz = z + dz;
                if !occ.bounds.contains(sx, sz) {
                    continue;
                }
                if !matches!(
                    occ.kind(sx, sz),
                    CellKind::Empty
                        | CellKind::Green
                        | CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Hedge
                        | CellKind::Pasture
                        | CellKind::Orchard
                ) {
                    continue;
                }
                occ.set(sx, sz, CellKind::Retaining, true);
            }
        }
    }
    for (x, z) in painted {
        let h = grid.height(x, z);
        for dir in Dir::ALL {
            let nx = x + dir.dx();
            let nz = z + dir.dz();
            if !occ.bounds.contains(nx, nz) {
                continue;
            }
            if grid.height(nx, nz) > h {
                continue;
            }
            if matches!(
                occ.kind(nx, nz),
                CellKind::Empty
                    | CellKind::Green
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Pasture
                    | CellKind::Hedge
                    | CellKind::Orchard
            ) {
                occ.set(nx, nz, CellKind::Retaining, true);
            }
        }
    }
}

fn stair_toward(x0: i32, z0: i32, x1: i32, z1: i32) -> CellKind {
    if (x1 - x0).abs() >= (z1 - z0).abs() {
        if x1 >= x0 {
            CellKind::RoadStairE
        } else {
            CellKind::RoadStairW
        }
    } else if z1 >= z0 {
        CellKind::RoadStairS
    } else {
        CellKind::RoadStairN
    }
}

fn place_riverside(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let mut rng = TownRng::salted(seed, 0x5135_51DE, origin_salt(search));
    let Some(yard) = find_riverside_site(occ, grid, search, town, keep_out, scenes, &mut rng)
    else {
        return;
    };
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    let (cx, cz) = yard.center();
    let along_x = wet_span(grid, yard) == Dir::East;
    // Mills take the river edge first so the wheel can sit on the SE-near
    // (east/south) face instead of hiding behind the mill house.
    place_riverside_mills(occ, grid, yard, lots, seed);
    let _ = place_granary_in_yard(occ, grid, yard, lots, seed);
    if along_x {
        for x in yard.min_x..=yard.max_x {
            if !grid.is_dry(x, cz) && !mill_occupies(occ, x, cz) {
                occ.set(x, cz, CellKind::Bridge, true);
                occ.set(x, cz - 1, CellKind::Bridge, true);
            }
        }
        for z in [cz - 3, cz + 3] {
            for x in (yard.min_x + 2..=yard.max_x - 2).step_by(4) {
                if grid.is_dry(x, z) && !mill_occupies(occ, x, z) {
                    occ.set(x, z, CellKind::Dock, true);
                }
            }
        }
    } else {
        for z in yard.min_z..=yard.max_z {
            if !grid.is_dry(cx, z) && !mill_occupies(occ, cx, z) {
                occ.set(cx, z, CellKind::Bridge, true);
                occ.set(cx - 1, z, CellKind::Bridge, true);
            }
        }
        for x in [cx - 3, cx + 3] {
            for z in (yard.min_z + 2..=yard.max_z - 2).step_by(4) {
                if grid.is_dry(x, z) && !mill_occupies(occ, x, z) {
                    occ.set(x, z, CellKind::Dock, true);
                }
            }
        }
    }
    let house_pads = [
        Rect::new(
            yard.min_x + 8,
            yard.min_z + 2,
            yard.min_x + 14,
            yard.min_z + 7,
        ),
        Rect::new(
            yard.max_x - 14,
            yard.max_z - 7,
            yard.max_x - 8,
            yard.max_z - 2,
        ),
        Rect::new(
            yard.min_x + 2,
            yard.max_z - 8,
            yard.min_x + 8,
            yard.max_z - 3,
        ),
        Rect::new(
            yard.max_x - 8,
            yard.min_z + 2,
            yard.max_x - 2,
            yard.min_z + 7,
        ),
    ];
    let mut houses = 0;
    for house in house_pads {
        if force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Cottage,
            house,
            Dir::South,
        )
        .is_some()
        {
            houses += 1;
            if houses >= 3 {
                break;
            }
        }
    }
    paint_riverside_ford_and_weirs(occ, grid, yard, along_x, cx, cz);
    scenes.push(Scene {
        kind: SceneKind::Riverside,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn paint_ford_span(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    along_x: bool,
    line: i32,
) -> bool {
    let (min_a, max_a, min_b, max_b) = if along_x {
        (yard.min_x, yard.max_x, yard.min_z, yard.max_z)
    } else {
        (yard.min_z, yard.max_z, yard.min_x, yard.max_x)
    };
    if line < min_b + 1 || line > max_b - 1 {
        return false;
    }
    let mut wet = 0;
    for a in min_a..=max_a {
        let (x, z) = if along_x { (a, line) } else { (line, a) };
        if !grid.is_dry(x, z) && !mill_occupies(occ, x, z) && occ.kind(x, z) != CellKind::Bridge {
            wet += 1;
        }
    }
    if wet < 6 {
        return false;
    }
    for a in min_a..=max_a {
        for db in -1..=1 {
            let b = line + db;
            let (x, z) = if along_x { (a, b) } else { (b, a) };
            if !yard.contains(x, z) || grid.is_dry(x, z) || mill_occupies(occ, x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Bridge | CellKind::Dock | CellKind::Harbor
            ) {
                continue;
            }
            occ.set(x, z, CellKind::Ford, true);
        }
    }
    true
}

fn paint_riverside_ford_and_weirs(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    along_x: bool,
    cx: i32,
    cz: i32,
) {
    for offset in [6, -6, 8, -8, 5, -5, 7, -7] {
        let line = if along_x { cz + offset } else { cx + offset };
        if paint_ford_span(occ, grid, yard, along_x, line) {
            break;
        }
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if grid.is_dry(x, z) || mill_occupies(occ, x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Bridge
                    | CellKind::Dock
                    | CellKind::Harbor
                    | CellKind::Ford
                    | CellKind::Quay
            ) {
                continue;
            }
            let chevron = if along_x {
                (x + (z - cz).abs() * 2) % 5 == 0
            } else {
                (z + (x - cx).abs() * 2) % 5 == 0
            };
            if chevron {
                occ.set(x, z, CellKind::Weir, true);
            }
        }
    }
}

fn place_riverside_mills(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
) {
    let _ = place_watermills(occ, grid, yard, lots, seed, 2);
}

fn place_watermills(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    limit: usize,
) -> usize {
    let (mw, md) = BuildingKind::Watermill.size();
    let mut mills = 0;
    // Site from a dry water-edge cell so the wheel can face east or south
    // (the SE iso near side) instead of hiding behind the mill house.
    for prefer_se in [true, false] {
        for z in (yard.min_z + 1)..yard.max_z {
            for x in (yard.min_x + 1)..yard.max_x {
                if mills >= limit {
                    return mills;
                }
                if !grid.is_dry(x, z) {
                    continue;
                }
                let water = if !grid.is_dry(x + 1, z) {
                    Dir::East
                } else if !grid.is_dry(x, z + 1) {
                    Dir::South
                } else if !prefer_se && !grid.is_dry(x - 1, z) {
                    Dir::West
                } else if !prefer_se && !grid.is_dry(x, z - 1) {
                    Dir::North
                } else {
                    continue;
                };
                let Some(pad) = mill_pad_on_edge(x, z, water, mw, md, yard) else {
                    continue;
                };
                if mill_pad_blocked(occ, pad) {
                    continue;
                }
                if mill_bank_too_steep(grid, pad) {
                    continue;
                }
                if mill_water_dir(grid, pad) != Some(water) {
                    continue;
                }
                let facing = water.opposite();
                if force_lot(occ, grid, lots, seed, BuildingKind::Watermill, pad, facing).is_none()
                {
                    continue;
                }
                paint_mill_works(occ, grid, yard, pad, water);
                mills += 1;
            }
        }
    }
    mills
}

fn mill_pad_on_edge(
    edge_x: i32,
    edge_z: i32,
    water: Dir,
    mw: i32,
    md: i32,
    yard: Rect,
) -> Option<Rect> {
    let pad = match water {
        Dir::East => Rect::new(
            edge_x - mw + 1,
            edge_z - md / 2,
            edge_x,
            edge_z - md / 2 + md - 1,
        ),
        Dir::West => Rect::new(
            edge_x,
            edge_z - md / 2,
            edge_x + mw - 1,
            edge_z - md / 2 + md - 1,
        ),
        Dir::South => Rect::new(
            edge_x - mw / 2,
            edge_z - md + 1,
            edge_x - mw / 2 + mw - 1,
            edge_z,
        ),
        Dir::North => Rect::new(
            edge_x - mw / 2,
            edge_z,
            edge_x - mw / 2 + mw - 1,
            edge_z + md - 1,
        ),
    };
    yard.contains(pad.min_x, pad.min_z)
        .then_some(pad)
        .filter(|pad| yard.contains(pad.max_x, pad.max_z))
}

fn mill_occupies(occ: &Occupancy, x: i32, z: i32) -> bool {
    matches!(
        occ.kind(x, z),
        CellKind::Building | CellKind::WaterWheel | CellKind::MillRace | CellKind::Sluice
    )
}

fn mill_bank_too_steep(grid: &HeightGrid, pad: Rect) -> bool {
    let (lo, hi) = grid.range(pad.min_x, pad.min_z, pad.max_x, pad.max_z);
    hi - lo > 5
}

fn mill_pad_blocked(occ: &Occupancy, pad: Rect) -> bool {
    for z in pad.min_z..=pad.max_z {
        for x in pad.min_x..=pad.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::Building
                    | CellKind::Dock
                    | CellKind::Bridge
                    | CellKind::Harbor
                    | CellKind::Ship
                    | CellKind::Boat
                    | CellKind::Quay
                    | CellKind::Crane
                    | CellKind::Breakwater
                    | CellKind::Lighthouse
                    | CellKind::WaterWheel
                    | CellKind::MillRace
                    | CellKind::Sluice
                    | CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
            ) {
                return true;
            }
        }
    }
    false
}

fn mill_water_dir(grid: &HeightGrid, pad: Rect) -> Option<Dir> {
    let mut best_se = None;
    let mut best_se_n = 0usize;
    let mut best = None;
    let mut best_n = 0usize;
    for dir in Dir::ALL {
        let n = mill_face_wet(grid, pad, dir);
        if n < 4 {
            continue;
        }
        if n > best_n {
            best_n = n;
            best = Some(dir);
        }
        if matches!(dir, Dir::East | Dir::South) && n > best_se_n {
            best_se_n = n;
            best_se = Some(dir);
        }
    }
    best_se.or(best)
}

fn mill_face_wet(grid: &HeightGrid, pad: Rect, dir: Dir) -> usize {
    match dir {
        Dir::East => (pad.min_z..=pad.max_z)
            .filter(|&z| !grid.is_dry(pad.max_x + 1, z))
            .count(),
        Dir::West => (pad.min_z..=pad.max_z)
            .filter(|&z| !grid.is_dry(pad.min_x - 1, z))
            .count(),
        Dir::South => (pad.min_x..=pad.max_x)
            .filter(|&x| !grid.is_dry(x, pad.max_z + 1))
            .count(),
        Dir::North => (pad.min_x..=pad.max_x)
            .filter(|&x| !grid.is_dry(x, pad.min_z - 1))
            .count(),
    }
}

fn paint_mill_works(occ: &mut Occupancy, _grid: &HeightGrid, yard: Rect, mill: Rect, water: Dir) {
    let along = water.dx().abs() == 1;
    let edge_x = if water == Dir::East {
        mill.max_x
    } else if water == Dir::West {
        mill.min_x
    } else {
        mill.center().0
    };
    let edge_z = if water == Dir::South {
        mill.max_z
    } else if water == Dir::North {
        mill.min_z
    } else {
        mill.center().1
    };
    let lo = if along { mill.min_z } else { mill.min_x };
    let hi = if along { mill.max_z } else { mill.max_x };
    let mid = (lo + hi) / 2;
    // Gap + axle in the first two columns, standing disk from 3..5 so the
    // wheel reads as a wheel, not planks on the mill wall. Span is 11
    // (radius 5) so the disk is at least 9 across.
    let _ = yard;
    for thick in 1..=5 {
        for span in mid - 5..=mid + 5 {
            let x = if along {
                edge_x + water.dx() * thick
            } else {
                span
            };
            let z = if along {
                span
            } else {
                edge_z + water.dz() * thick
            };
            if !occ.bounds.contains(x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Building
                    | CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Ship
                    | CellKind::Boat
                    | CellKind::Quay
                    | CellKind::Crane
                    | CellKind::Breakwater
                    | CellKind::Lighthouse
                    | CellKind::Dock
            ) {
                continue;
            }
            occ.set(x, z, CellKind::WaterWheel, true);
        }
    }
    let side = if along { Dir::South } else { Dir::East };
    let mut race = 0;
    for step in 1..=12 {
        let mut painted_step = false;
        for thick in 1..=3 {
            let x = edge_x + water.dx() * thick + side.dx() * step;
            let z = edge_z + water.dz() * thick + side.dz() * step;
            if !yard.contains(x, z) || !occ.bounds.contains(x, z) {
                continue;
            }
            if matches!(occ.kind(x, z), CellKind::WaterWheel | CellKind::Building) {
                continue;
            }
            let raceable = matches!(
                occ.kind(x, z),
                CellKind::Empty
                    | CellKind::Green
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Harbor
                    | CellKind::MillRace
                    | CellKind::Sluice
            );
            if raceable {
                let painted = if race == 0 && thick == 2 {
                    CellKind::Sluice
                } else {
                    CellKind::MillRace
                };
                occ.set(x, z, painted, true);
                painted_step = true;
            }
        }
        if painted_step {
            race += 1;
        }
        if race >= 8 {
            break;
        }
    }
}

fn place_manor(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let mut rng = TownRng::salted(seed, 0x4A40_BBE7, origin_salt(search));
    let Some(yard) = find_manor_site(occ, grid, search, town, keep_out, &mut rng) else {
        return;
    };
    if mill_sail_keepout(lots, yard) || landmark_blocked(scenes, yard) {
        return;
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    let gate_dir = manor_gate_dir(grid, yard);
    let motte = motte_rect(yard, gate_dir.opposite());
    let keep = motte.deflate(3);
    occ.fill(motte, CellKind::WatchPost, true);
    occ.fill(keep, CellKind::FortressKeep, true);
    paint_motte_ditch(occ, yard, motte);
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if !yard.on_edge(x, z) || motte.contains(x, z) {
                continue;
            }
            occ.set(x, z, CellKind::Palisade, true);
        }
    }
    paint_bailey_gate(occ, yard, gate_dir, motte);
    let inner = bailey_inner(yard, motte, gate_dir);
    let hall = Rect::new(inner.min_x, inner.min_z, inner.min_x + 13, inner.min_z + 11);
    if inner.contains(hall.max_x, hall.max_z) {
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::TownHall,
            hall,
            gate_dir,
        );
    }
    let stables = Rect::new(
        inner.max_x.saturating_sub(13).max(inner.min_x),
        inner.max_z.saturating_sub(9).max(inner.min_z),
        inner.max_x,
        inner.max_z,
    );
    if stables.width() >= 10
        && stables.depth() >= 7
        && !stables.intersects(hall)
        && !motte.intersects(stables)
    {
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Barn,
            stables,
            gate_dir.opposite(),
        );
    }
    scenes.push(Scene {
        kind: SceneKind::Manor,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn motte_rect(yard: Rect, uphill: Dir) -> Rect {
    match uphill {
        Dir::North => Rect::new(
            yard.min_x + 12,
            yard.min_z + 1,
            yard.min_x + 26,
            yard.min_z + 15,
        ),
        Dir::South => Rect::new(
            yard.min_x + 12,
            yard.max_z - 15,
            yard.min_x + 26,
            yard.max_z - 1,
        ),
        Dir::West => Rect::new(
            yard.min_x + 1,
            yard.min_z + 8,
            yard.min_x + 15,
            yard.min_z + 22,
        ),
        Dir::East => Rect::new(
            yard.max_x - 15,
            yard.min_z + 8,
            yard.max_x - 1,
            yard.min_z + 22,
        ),
    }
}

fn paint_motte_ditch(occ: &mut Occupancy, yard: Rect, motte: Rect) {
    let ring = motte.inflate(1);
    for z in ring.min_z..=ring.max_z {
        for x in ring.min_x..=ring.max_x {
            if !yard.contains(x, z) || motte.contains(x, z) {
                continue;
            }
            if occ.kind(x, z) == CellKind::Green {
                occ.set(x, z, CellKind::SiegeTrench, true);
            }
        }
    }
}

fn paint_bailey_gate(occ: &mut Occupancy, yard: Rect, dir: Dir, motte: Rect) {
    let (cx, cz) = yard.center();
    let (gx, gz) = match dir {
        Dir::North => (cx, yard.min_z),
        Dir::South => (cx, yard.max_z),
        Dir::West => (yard.min_x, cz),
        Dir::East => (yard.max_x, cz),
    };
    let along_x = dir == Dir::North || dir == Dir::South;
    for i in -1..=1 {
        let x = gx + if along_x { i } else { 0 };
        let z = gz + if along_x { 0 } else { i };
        if motte.contains(x, z) {
            continue;
        }
        occ.set(x, z, CellKind::PalisadeGate, true);
    }
}

fn bailey_inner(yard: Rect, motte: Rect, gate: Dir) -> Rect {
    let inner = yard.deflate(2);
    match gate {
        Dir::South => Rect::new(inner.min_x, motte.max_z + 2, inner.max_x, inner.max_z),
        Dir::North => Rect::new(inner.min_x, inner.min_z, inner.max_x, motte.min_z - 2),
        Dir::East => Rect::new(motte.max_x + 2, inner.min_z, inner.max_x, inner.max_z),
        Dir::West => Rect::new(inner.min_x, inner.min_z, motte.min_x - 2, inner.max_z),
    }
}

fn place_hunting_lodge(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let mut rng = TownRng::salted(seed, 0xDEE4_10D6, origin_salt(search));
    let Some(yard) = find_inland_site(
        occ,
        grid,
        search,
        town,
        keep_out.inflate(12),
        40,
        32,
        false,
        &mut rng,
    )
    .or_else(|| {
        find_inland_site(
            occ,
            grid,
            search,
            town,
            keep_out.inflate(8),
            36,
            28,
            true,
            &mut rng,
        )
    }) else {
        return;
    };
    if landmark_blocked(scenes, yard)
        || mill_sail_keepout(lots, yard.inflate(4))
        || scenes.iter().any(|scene| scene.rect.intersects(yard))
    {
        return;
    }
    occ.fill(yard, CellKind::Green, true);
    let (lw, ld) = BuildingKind::HuntingLodge.size();
    let lodge = Rect::new(
        yard.min_x + 2,
        yard.min_z + 2,
        yard.min_x + 1 + lw,
        yard.min_z + 1 + ld,
    );
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::HuntingLodge,
        lodge,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    let (bw, bd) = BuildingKind::Barn.size();
    let stables = Rect::new(
        yard.min_x + 2,
        yard.max_z - bd - 1,
        yard.min_x + 1 + bw,
        yard.max_z - 2,
    );
    if stables.max_z < yard.max_z
        && stables.min_z > lodge.max_z + 1
        && grid.rect_is_poi_buildable(stables)
    {
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Barn,
            stables,
            Dir::North,
        );
    }
    let kennel = Rect::new(
        lodge.max_x + 3,
        yard.min_z + 3,
        lodge.max_x + 7,
        yard.min_z + 6,
    );
    if yard.contains(kennel.max_x, kennel.max_z) {
        occ.fill(kennel, CellKind::Cage, true);
    }
    let run = Rect::new(
        kennel.min_x,
        kennel.max_z + 1,
        kennel.max_x + 3,
        kennel.max_z + 7,
    );
    if yard.contains(run.max_x, run.max_z) {
        for z in run.min_z..=run.max_z {
            for x in run.min_x..=run.max_x {
                if matches!(
                    occ.kind(x, z),
                    CellKind::Green | CellKind::Eave | CellKind::Empty
                ) {
                    occ.set(
                        x,
                        z,
                        if run.on_edge(x, z) && z != kennel.max_z + 1 {
                            CellKind::FieldWall
                        } else {
                            CellKind::Pasture
                        },
                        true,
                    );
                }
            }
        }
    }
    let park = Rect::new(
        yard.min_x + lw + 6,
        yard.min_z + 10,
        yard.max_x - 2,
        yard.max_z - 2,
    );
    if park.width() >= 10 && park.depth() >= 10 {
        for z in park.min_z..=park.max_z {
            for x in park.min_x..=park.max_x {
                if matches!(
                    occ.kind(x, z),
                    CellKind::Green | CellKind::Eave | CellKind::Pasture
                ) {
                    occ.set(
                        x,
                        z,
                        if park.on_edge(x, z) {
                            CellKind::FieldWall
                        } else if x % 4 == 1 && z % 4 == 1 {
                            CellKind::Orchard
                        } else {
                            CellKind::Pasture
                        },
                        true,
                    );
                }
            }
        }
    }
    scenes.push(Scene {
        kind: SceneKind::HuntingLodge,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn place_vineyard(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let mut rng = TownRng::salted(seed, 0xA11E_71ED, origin_salt(search));
    let Some(yard) = find_vineyard_site(occ, grid, search, town, keep_out, scenes, &mut rng) else {
        return;
    };
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if yard.on_edge(x, z) {
                occ.set(x, z, CellKind::TownWall, true);
            }
        }
    }
    let corners = [
        (yard.min_x, yard.min_z),
        (yard.max_x - 2, yard.min_z),
        (yard.min_x, yard.max_z - 2),
        (yard.max_x - 2, yard.max_z - 2),
    ];
    for (x, z) in corners {
        occ.fill(Rect::new(x, z, x + 2, z + 2), CellKind::TownTower, true);
    }
    let gate_dir = manor_gate_dir(grid, yard);
    paint_manor_gate(occ, yard, gate_dir);
    let inner = yard.deflate(3);
    let (_, cz) = inner.center();
    let cloister = Rect::new(inner.max_x - 8, cz - 3, inner.max_x - 2, cz + 3);
    occ.fill(cloister, CellKind::Arcade, true);
    occ.fill(cloister.deflate(1), CellKind::Green, true);
    let press = Rect::new(
        inner.min_x + 1,
        inner.min_z + 1,
        inner.min_x + 9,
        inner.min_z + 6,
    );
    let _ = force_lot_poi(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Winepress,
        press,
        gate_dir.opposite(),
    );
    let cellar = Rect::new(
        inner.min_x + 1,
        inner.max_z - 6,
        inner.min_x + 8,
        inner.max_z - 1,
    );
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Cottage,
        cellar,
        gate_dir,
    );
    let village = vineyard_village_strip(yard, gate_dir.opposite());
    place_vineyard_cottages(occ, grid, lots, seed, village, gate_dir);
    paint_vineyard_inner_rows(occ, grid, inner, cloister);
    let apron = vineyard_apron(yard, gate_dir);
    paint_vineyard_terraces(occ, grid, yard, apron, gate_dir);
    scenes.push(Scene {
        kind: SceneKind::Vineyard,
        rect: union_scene_rect(union_scene_rect(yard, apron), village).inflate(SCENE_YARD_MARGIN),
    });
}

fn vineyard_apron(yard: Rect, dir: Dir) -> Rect {
    match dir {
        Dir::South => Rect::new(
            yard.min_x - 4,
            yard.max_z + 1,
            yard.max_x + 4,
            yard.max_z + 16,
        ),
        Dir::North => Rect::new(
            yard.min_x - 4,
            yard.min_z - 16,
            yard.max_x + 4,
            yard.min_z - 1,
        ),
        Dir::East => Rect::new(
            yard.max_x + 1,
            yard.min_z - 4,
            yard.max_x + 16,
            yard.max_z + 4,
        ),
        Dir::West => Rect::new(
            yard.min_x - 16,
            yard.min_z - 4,
            yard.min_x - 1,
            yard.max_z + 4,
        ),
    }
}

fn paint_vineyard_inner_rows(occ: &mut Occupancy, grid: &HeightGrid, inner: Rect, cloister: Rect) {
    let (lo, _) = grid.range(inner.min_x, inner.min_z, inner.max_x, inner.max_z);
    for z in inner.min_z..=inner.max_z {
        for x in inner.min_x..=inner.max_x {
            if cloister.contains(x, z) || occ.kind(x, z) != CellKind::Green {
                continue;
            }
            if !grid.is_dry(x, z) {
                continue;
            }
            let band = (grid.height(x, z) - lo).rem_euclid(3);
            occ.set(
                x,
                z,
                if band == 0 {
                    CellKind::Retaining
                } else {
                    CellKind::Vine
                },
                true,
            );
        }
    }
}

fn paint_vineyard_terraces(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    apron: Rect,
    gate_dir: Dir,
) {
    let (lo, _) = grid.range(apron.min_x, apron.min_z, apron.max_x, apron.max_z);
    for z in apron.min_z..=apron.max_z {
        for x in apron.min_x..=apron.max_x {
            if yard.contains(x, z) || !occ.bounds.contains(x, z) {
                continue;
            }
            if !grid.is_dry(x, z)
                || Dir::ALL
                    .iter()
                    .any(|dir| !grid.is_dry(x + dir.dx(), z + dir.dz()))
            {
                continue;
            }
            if !riverside_reclaim(occ.kind(x, z)) && occ.kind(x, z) != CellKind::Green {
                continue;
            }
            let nx = x + gate_dir.dx();
            let nz = z + gate_dir.dz();
            let drop = grid.height(x, z) >= grid.height(nx, nz) + 2;
            let contour = (grid.height(x, z) - lo).rem_euclid(3) == 0;
            let step = match gate_dir {
                Dir::North | Dir::South => (z - yard.min_z).rem_euclid(2) == 0,
                Dir::East | Dir::West => (x - yard.min_x).rem_euclid(2) == 0,
            };
            if step || drop || contour {
                occ.set(x, z, CellKind::Retaining, true);
            } else {
                occ.set(x, z, CellKind::Vine, true);
            }
        }
    }
}

fn union_scene_rect(a: Rect, b: Rect) -> Rect {
    Rect::new(
        a.min_x.min(b.min_x),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_z.max(b.max_z),
    )
}

fn vineyard_village_strip(yard: Rect, up: Dir) -> Rect {
    match up {
        Dir::North => Rect::new(
            yard.min_x + 2,
            yard.min_z - 11,
            yard.min_x + 18,
            yard.min_z - 4,
        ),
        Dir::South => Rect::new(
            yard.min_x + 2,
            yard.max_z + 4,
            yard.min_x + 18,
            yard.max_z + 11,
        ),
        Dir::East => Rect::new(
            yard.max_x + 4,
            yard.min_z + 2,
            yard.max_x + 11,
            yard.min_z + 18,
        ),
        Dir::West => Rect::new(
            yard.min_x - 11,
            yard.min_z + 2,
            yard.min_x - 4,
            yard.min_z + 18,
        ),
    }
}

fn place_vineyard_cottages(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    strip: Rect,
    gate_dir: Dir,
) {
    let houses = if strip.width() >= 16 {
        [
            Rect::new(strip.min_x, strip.min_z, strip.min_x + 7, strip.min_z + 6),
            Rect::new(
                strip.min_x + 9,
                strip.min_z,
                strip.min_x + 16,
                strip.min_z + 6,
            ),
        ]
    } else {
        [
            Rect::new(strip.min_x, strip.min_z, strip.min_x + 7, strip.min_z + 6),
            Rect::new(
                strip.min_x,
                strip.min_z + 8,
                strip.min_x + 7,
                strip.min_z + 14,
            ),
        ]
    };
    for (i, rect) in houses.into_iter().enumerate() {
        let facing = if i == 0 {
            gate_dir
        } else {
            gate_dir.opposite()
        };
        let _ = force_lot(occ, grid, lots, seed, BuildingKind::Cottage, rect, facing);
    }
}

fn near_gothic(occ: &Occupancy, rect: Rect) -> bool {
    let pad = rect.inflate(28);
    for z in pad.min_z..=pad.max_z {
        for x in pad.min_x..=pad.max_x {
            if !occ.bounds.contains(x, z) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::CathedralNave
                    | CellKind::CathedralTransept
                    | CellKind::CathedralChoir
                    | CellKind::CathedralTower
            ) {
                return true;
            }
        }
    }
    false
}

fn landmark_blocked(scenes: &[Scene], rect: Rect) -> bool {
    scenes.iter().any(|scene| {
        if !matches!(
            scene.kind,
            SceneKind::Cathedral
                | SceneKind::CathedralClose
                | SceneKind::Monastery
                | SceneKind::Manor
                | SceneKind::Vineyard
                | SceneKind::Frontier
                | SceneKind::Harbour
                | SceneKind::MountainFortress
                | SceneKind::Gorge
                | SceneKind::StaveChurch
                | SceneKind::Caravanserai
                | SceneKind::RuinedAbbey
                | SceneKind::CastleRuin
                | SceneKind::BanditHideout
                | SceneKind::BanditWarCamp
                | SceneKind::Riverside
                | SceneKind::TollBridge
                | SceneKind::CharcoalCamp
                | SceneKind::RoadsideInn
                | SceneKind::PillagerCamp
                | SceneKind::PillagerStronghold
                | SceneKind::RuinedCastle
                | SceneKind::WalledMarket
                | SceneKind::MillHamlet
                | SceneKind::Beacon
                | SceneKind::Quarry
                | SceneKind::SiegeCamp
                | SceneKind::HuntingLodge
                | SceneKind::Shipyard
                | SceneKind::RidgeMill
                | SceneKind::PilgrimChapel
                | SceneKind::CathedralCity
        ) {
            return false;
        }
        let pad = if matches!(
            scene.kind,
            SceneKind::PillagerStronghold | SceneKind::RuinedCastle
        ) {
            scene.rect.inflate(WAR_SCENE_CROP)
        } else if scene.kind == SceneKind::MountainFortress {
            scene.rect.inflate(MIN_SETTLEMENT_GAP)
        } else {
            scene.rect.deflate(2)
        };
        pad.intersects(rect)
    })
}

fn place_stave_church_scene(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    palette: PaletteKind,
    scenes: &mut Vec<Scene>,
) {
    if palette != PaletteKind::Spruce {
        return;
    }
    let mut rng = TownRng::salted(seed, 0x57A7_E001, origin_salt(search));
    let Some(yard) = find_gentle_site(occ, grid, search, town, keep_out, 22, 20, 10, &mut rng)
        .or_else(|| find_site(occ, grid, search, town, keep_out, 20, 16, false, &mut rng))
    else {
        return;
    };
    if landmark_blocked(scenes, yard) || near_gothic(occ, yard) {
        return;
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    let church = Rect::new(
        yard.min_x + 2,
        yard.min_z + 2,
        yard.min_x + 16,
        yard.min_z + 12,
    );
    if force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::StaveChurch,
        church,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    let house = Rect::new(
        yard.min_x + 2,
        yard.max_z - 7,
        yard.min_x + 9,
        yard.max_z - 2,
    );
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Cottage,
        house,
        Dir::North,
    );
    scenes.push(Scene {
        kind: SceneKind::StaveChurch,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn place_caravanserai(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    palette: PaletteKind,
    scenes: &mut Vec<Scene>,
) {
    if palette != PaletteKind::Sandstone {
        return;
    }
    let mut rng = TownRng::salted(seed, 0xCA5A_7E51, origin_salt(search));
    let Some(yard) = find_gentle_site(occ, grid, search, town, keep_out, 26, 22, 12, &mut rng)
        .or_else(|| find_site(occ, grid, search, town, keep_out, 22, 18, false, &mut rng))
    else {
        return;
    };
    if landmark_blocked(scenes, yard) {
        return;
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if yard.on_edge(x, z) {
                occ.set(x, z, CellKind::TownWall, true);
            }
        }
    }
    let corners = [
        (yard.min_x, yard.min_z),
        (yard.max_x - 2, yard.min_z),
        (yard.min_x, yard.max_z - 2),
        (yard.max_x - 2, yard.max_z - 2),
    ];
    for (x, z) in corners {
        occ.fill(Rect::new(x, z, x + 2, z + 2), CellKind::TownTower, true);
    }
    let gate_dir = manor_gate_dir(grid, yard);
    paint_manor_gate(occ, yard, gate_dir);
    let inner = yard.deflate(3);
    occ.fill(inner, CellKind::Arcade, true);
    let court = inner.deflate(2);
    occ.fill(court, CellKind::Plaza, true);
    let (cx, cz) = court.center();
    occ.fill(
        Rect::new(cx - 1, cz - 1, cx + 1, cz + 1),
        CellKind::Fountain,
        true,
    );
    let lodge_a = Rect::new(
        inner.min_x + 1,
        inner.min_z + 1,
        inner.min_x + 8,
        inner.min_z + 6,
    );
    let lodge_b = Rect::new(
        inner.max_x - 8,
        inner.min_z + 1,
        inner.max_x - 1,
        inner.min_z + 6,
    );
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Townhouse,
        lodge_a,
        gate_dir.opposite(),
    );
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Townhouse,
        lodge_b,
        gate_dir.opposite(),
    );
    scenes.push(Scene {
        kind: SceneKind::Caravanserai,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn place_gorge_town(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let mut rng = TownRng::salted(seed, 0x60B6_E11A, origin_salt(search));
    let Some(yard) = find_gorge_site(occ, grid, search, town, keep_out, scenes, &mut rng) else {
        return;
    };
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    let river_ew = wet_span(grid, yard) == Dir::East;
    paint_gorge_ravine(occ, grid, yard, river_ew);
    place_gorge_houses(occ, grid, yard, lots, seed, river_ew);
    paint_gorge_bridge_gate(occ, grid, yard, river_ew);
    paint_gorge_eaves(occ, grid, yard, lots, river_ew);
    paint_gorge_terraces(occ, grid, yard, river_ew);
    scenes.push(Scene {
        kind: SceneKind::Gorge,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn gorge_ravine_axis(grid: &HeightGrid, yard: Rect, river_ew: bool) -> i32 {
    let mut best = i32::MAX;
    let mut axis = if river_ew {
        yard.center().1
    } else {
        yard.center().0
    };
    if river_ew {
        for z in yard.min_z..=yard.max_z {
            let mut sum = 0;
            let mut n = 0;
            for x in yard.min_x..=yard.max_x {
                sum += grid.height(x, z);
                n += 1;
            }
            if n > 0 && sum / n < best {
                best = sum / n;
                axis = z;
            }
        }
    } else {
        for x in yard.min_x..=yard.max_x {
            let mut sum = 0;
            let mut n = 0;
            for z in yard.min_z..=yard.max_z {
                sum += grid.height(x, z);
                n += 1;
            }
            if n > 0 && sum / n < best {
                best = sum / n;
                axis = x;
            }
        }
    }
    axis
}

fn paint_gorge_ravine(occ: &mut Occupancy, grid: &HeightGrid, yard: Rect, river_ew: bool) {
    let axis = gorge_ravine_axis(grid, yard, river_ew);
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            let on_channel = if river_ew {
                (z - axis).abs() <= 2
            } else {
                (x - axis).abs() <= 2
            };
            let wet = !grid.is_dry(x, z);
            if !(on_channel || wet) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Green
                    | CellKind::Empty
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Hedge
                    | CellKind::Orchard
                    | CellKind::Pasture
            ) {
                occ.set(x, z, CellKind::Harbor, true);
            }
        }
    }
}

fn find_gorge_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 40;
    let d = 36;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 8;
    while z + d < search.max_z {
        let mut x = search.min_x + 8;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 14;
            if town.inflate(10).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if scenes.iter().any(|scene| {
                matches!(
                    scene.kind,
                    SceneKind::Riverside
                        | SceneKind::Harbour
                        | SceneKind::Manor
                        | SceneKind::Vineyard
                        | SceneKind::Frontier
                        | SceneKind::Cathedral
                        | SceneKind::CathedralClose
                ) && scene.rect.deflate(4).intersects(rect)
            }) {
                continue;
            }
            if !riverside_yard_free(occ, rect) {
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            if hi - lo < 10 {
                continue;
            }
            let (cx, cz) = rect.center();
            let wet = i32::from(!grid.is_dry(cx, cz))
                + i32::from(!grid.is_dry(rect.min_x + 6, cz))
                + i32::from(!grid.is_dry(rect.max_x - 6, cz))
                + i32::from(!grid.is_dry(cx, rect.min_z + 6))
                + i32::from(!grid.is_dry(cx, rect.max_z - 6));
            let banks = i32::from(grid.is_dry(cx, rect.min_z + 2))
                + i32::from(grid.is_dry(cx, rect.max_z - 2))
                + i32::from(grid.is_dry(rect.min_x + 2, cz))
                + i32::from(grid.is_dry(rect.max_x - 2, cz));
            if banks < 2 {
                continue;
            }
            let score = (hi - lo) + wet * 6 + banks * 3 + rng.gen_range(0, 4);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 12;
    }
    best
}

fn paint_gorge_bridge_gate(occ: &mut Occupancy, grid: &HeightGrid, yard: Rect, river_ew: bool) {
    let (cx, cz) = yard.center();
    let axis = gorge_ravine_axis(grid, yard, river_ew);
    if river_ew {
        for z in yard.min_z..=yard.max_z {
            for dx in -1..=1 {
                let x = cx + dx;
                if !yard.contains(x, z) {
                    continue;
                }
                let kind = occ.kind(x, z);
                if matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                ) {
                    continue;
                }
                let wet = !grid.is_dry(x, z) || kind == CellKind::Harbor;
                occ.set(
                    x,
                    z,
                    if wet {
                        CellKind::Bridge
                    } else {
                        CellKind::Road
                    },
                    true,
                );
            }
        }
        for z in yard.min_z..=yard.max_z {
            for x in yard.min_x..=yard.max_x {
                if (x - cx).abs() <= 2
                    && matches!(occ.kind(x, z), CellKind::Harbor | CellKind::Road)
                    && ((x - cx).abs() <= 1 || occ.kind(x, z) == CellKind::Harbor)
                {
                    let near_drop = occ.kind(x, z) == CellKind::Harbor
                        || !grid.is_dry(x, z)
                        || Dir::ALL.iter().any(|dir| {
                            matches!(
                                occ.kind(x + dir.dx(), z + dir.dz()),
                                CellKind::Harbor | CellKind::Bridge
                            )
                        });
                    if near_drop {
                        occ.set(x, z, CellKind::Bridge, true);
                    }
                }
            }
        }
        for side in [-1, 1] {
            let gz = (axis + side * 8).clamp(yard.min_z + 1, yard.max_z - 1);
            for dx in -1..=1 {
                occ.set(cx + dx, gz, CellKind::TownGate, true);
            }
            let tx = (cx + 3).clamp(yard.min_x, yard.max_x - 2);
            occ.fill(
                Rect::new(tx, gz - 1, tx + 2, gz + 1),
                CellKind::TownTower,
                true,
            );
        }
    } else {
        for x in yard.min_x..=yard.max_x {
            for dz in -1..=1 {
                let z = cz + dz;
                if !yard.contains(x, z) {
                    continue;
                }
                let kind = occ.kind(x, z);
                if matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                ) {
                    continue;
                }
                let wet = !grid.is_dry(x, z) || kind == CellKind::Harbor;
                occ.set(
                    x,
                    z,
                    if wet {
                        CellKind::Bridge
                    } else {
                        CellKind::Road
                    },
                    true,
                );
            }
        }
        for z in yard.min_z..=yard.max_z {
            for x in yard.min_x..=yard.max_x {
                if (z - cz).abs() <= 2
                    && matches!(occ.kind(x, z), CellKind::Harbor | CellKind::Road)
                    && ((z - cz).abs() <= 1 || occ.kind(x, z) == CellKind::Harbor)
                {
                    let near_drop = occ.kind(x, z) == CellKind::Harbor
                        || !grid.is_dry(x, z)
                        || Dir::ALL.iter().any(|dir| {
                            matches!(
                                occ.kind(x + dir.dx(), z + dir.dz()),
                                CellKind::Harbor | CellKind::Bridge
                            )
                        });
                    if near_drop {
                        occ.set(x, z, CellKind::Bridge, true);
                    }
                }
            }
        }
        for side in [-1, 1] {
            let gx = (axis + side * 8).clamp(yard.min_x + 1, yard.max_x - 1);
            for dz in -1..=1 {
                occ.set(gx, cz + dz, CellKind::TownGate, true);
            }
            let tz = (cz + 3).clamp(yard.min_z, yard.max_z - 2);
            occ.fill(
                Rect::new(gx - 1, tz, gx + 1, tz + 2),
                CellKind::TownTower,
                true,
            );
        }
    }
}

fn paint_gorge_terraces(occ: &mut Occupancy, grid: &HeightGrid, yard: Rect, along_x: bool) {
    let bands = if along_x {
        [
            yard.min_z + 2,
            yard.min_z + 8,
            yard.min_z + 14,
            yard.max_z - 14,
            yard.max_z - 8,
            yard.max_z - 2,
        ]
    } else {
        [
            yard.min_x + 2,
            yard.min_x + 8,
            yard.min_x + 14,
            yard.max_x - 14,
            yard.max_x - 8,
            yard.max_x - 2,
        ]
    };
    for &band in &bands {
        if along_x {
            for x in yard.min_x + 3..=yard.max_x - 3 {
                if !grid.is_dry(x, band) {
                    continue;
                }
                if matches!(
                    occ.kind(x, band),
                    CellKind::Green | CellKind::Empty | CellKind::Farm | CellKind::FarmEdge
                ) {
                    occ.set(x, band, CellKind::Retaining, true);
                }
                if band < yard.max_z
                    && grid.is_dry(x, band + 1)
                    && occ.kind(x, band + 1) == CellKind::Green
                    && (x - yard.min_x) % 5 == 0
                {
                    occ.set(x, band + 1, stair_toward(x, band, x, band + 2), true);
                }
            }
        } else {
            for z in yard.min_z + 3..=yard.max_z - 3 {
                if !grid.is_dry(band, z) {
                    continue;
                }
                if matches!(
                    occ.kind(band, z),
                    CellKind::Green | CellKind::Empty | CellKind::Farm | CellKind::FarmEdge
                ) {
                    occ.set(band, z, CellKind::Retaining, true);
                }
                if band < yard.max_x
                    && grid.is_dry(band + 1, z)
                    && occ.kind(band + 1, z) == CellKind::Green
                    && (z - yard.min_z) % 5 == 0
                {
                    occ.set(band + 1, z, stair_toward(band, z, band + 2, z), true);
                }
            }
        }
    }
}

fn place_gorge_houses(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    river_ew: bool,
) {
    let axis = gorge_ravine_axis(grid, yard, river_ew);
    let (cx, cz) = yard.center();
    let mut placed = 0;
    let mut z = yard.min_z + 1;
    while z + 7 <= yard.max_z && placed < 6 {
        let mut x = yard.min_x + 1;
        while x + 8 <= yard.max_x && placed < 6 {
            if river_ew && (x + 4 - cx).abs() < 5 {
                x += 3;
                continue;
            }
            if !river_ew && (z + 3 - cz).abs() < 5 {
                x += 3;
                continue;
            }
            let pad = Rect::new(x, z, x + 7, z + 6);
            let facing = if river_ew {
                if z + 3 <= axis {
                    Dir::South
                } else {
                    Dir::North
                }
            } else if x + 4 <= axis {
                Dir::East
            } else {
                Dir::West
            };
            let kind = if placed % 2 == 0 {
                BuildingKind::Townhouse
            } else {
                BuildingKind::Cottage
            };
            if force_lot(occ, grid, lots, seed, kind, pad, facing).is_some() {
                placed += 1;
                x += 9;
                continue;
            }
            x += 3;
        }
        z += 4;
    }
}

fn paint_gorge_eaves(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    lots: &[Lot],
    river_ew: bool,
) {
    let toward = if river_ew {
        [Dir::South, Dir::North]
    } else {
        [Dir::East, Dir::West]
    };
    for lot in lots {
        if !yard.intersects(lot.rect) {
            continue;
        }
        if !matches!(lot.kind, BuildingKind::Cottage | BuildingKind::Townhouse) {
            continue;
        }
        for dir in toward {
            for z in lot.rect.min_z..=lot.rect.max_z {
                for x in lot.rect.min_x..=lot.rect.max_x {
                    if !lot.rect.on_edge(x, z) {
                        continue;
                    }
                    let nx = x + dir.dx();
                    let nz = z + dir.dz();
                    if !yard.contains(nx, nz) {
                        continue;
                    }
                    if matches!(
                        occ.kind(nx, nz),
                        CellKind::Green | CellKind::Empty | CellKind::Eave
                    ) && grid.is_dry(nx, nz)
                    {
                        occ.set(nx, nz, CellKind::Eave, true);
                    }
                }
            }
        }
    }
}

fn place_outskirts(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut samples = Vec::new();
    for z in search.min_z..=search.max_z {
        for x in search.min_x..=search.max_x {
            if !is_road_cell(occ.kind(x, z)) {
                continue;
            }
            if (x + z).rem_euclid(11) != 0 {
                continue;
            }
            if town.inflate(6).contains(x, z) || keep_out.contains(x, z) {
                continue;
            }
            samples.push((x, z));
        }
    }
    let mut inns = 0;
    let mut hamlets = 0;
    let mut orchards = 0;
    let mut shrines = 0;
    let mut farms = 0;
    let mut pastures = 0;
    let mut cottages = 0;
    let mut workshops = 0;
    for &(x, z) in &samples {
        if shrines < 6 && place_wayside_shrine(occ, grid, x, z) {
            shrines += 1;
        }
        paint_roadside_hedge_and_wall(occ, grid, x, z);
        if farms < 12 && place_roadside_farm(occ, grid, town, keep_out, x, z) {
            farms += 1;
        }
        if pastures < 6 && place_roadside_pasture(occ, grid, town, keep_out, x, z, scenes) {
            pastures += 1;
        }
        if orchards < 6 && place_roadside_orchard(occ, grid, search, town, keep_out, x, z, scenes) {
            orchards += 1;
        }
        if orchards < 10 && place_roadside_copse(occ, grid, town, keep_out, x, z, scenes) {
            orchards += 1;
        }
        if cottages < 12
            && rng.chance(1, 2)
            && place_roadside_cottage(occ, grid, lots, seed, town, keep_out, x, z, scenes)
        {
            cottages += 1;
        }
        if workshops < 6
            && rng.chance(1, 3)
            && place_roadside_workshop(occ, grid, lots, seed, town, keep_out, x, z, scenes)
        {
            workshops += 1;
        }
        if inns < 4
            && rng.chance(1, 3)
            && place_roadside_inn(occ, grid, lots, seed, town, keep_out, x, z, scenes)
        {
            inns += 1;
        }
        if hamlets < 4
            && rng.chance(1, 4)
            && place_roadside_hamlet(occ, grid, lots, seed, town, keep_out, x, z, scenes)
        {
            hamlets += 1;
        }
    }
    let mut mills = 0;
    for &(x, z) in samples.iter().step_by(5) {
        if mills >= 2 {
            break;
        }
        let rect = Rect::new(x + 8, z - 3, x + 14, z + 3);
        if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
            continue;
        }
        if try_mill_site(occ, grid, lots, seed, rect, scenes) {
            mills += 1;
        }
    }
    densify_empty_fields(occ, grid, search, town, keep_out, scenes);
    place_island_village(occ, grid, search, town, keep_out, lots, seed, scenes);
    let mut far_inns = 0;
    let mut far_shrines = 0;
    for &(x, z) in &samples {
        if town.inflate(48).contains(x, z) {
            continue;
        }
        if far_shrines < 4 && place_wayside_shrine(occ, grid, x, z) {
            far_shrines += 1;
        }
        if far_inns < 4 && place_roadside_inn(occ, grid, lots, seed, town, keep_out, x, z, scenes) {
            far_inns += 1;
        }
    }
}

fn is_road_cell(kind: CellKind) -> bool {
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

/// Closed paddock walls around farms and pastures. Not countryside ribbons.
pub(crate) fn paint_farm_paddocks(occ: &mut Occupancy) {
    let bounds = occ.bounds;
    let mut walls = Vec::new();
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if !matches!(
                occ.kind(x, z),
                CellKind::Farm | CellKind::FarmEdge | CellKind::Pasture | CellKind::Orchard
            ) {
                continue;
            }
            for dir in Dir::ALL {
                let nx = x + dir.dx();
                let nz = z + dir.dz();
                if matches!(
                    occ.kind(nx, nz),
                    CellKind::Empty | CellKind::Green | CellKind::Hedge
                ) {
                    walls.push((nx, nz));
                }
            }
        }
    }
    for (x, z) in walls {
        if matches!(
            occ.kind(x, z),
            CellKind::Empty | CellKind::Green | CellKind::Hedge
        ) {
            occ.set(x, z, CellKind::FieldWall, true);
        }
    }
}

fn paint_roadside_hedge_and_wall(occ: &mut Occupancy, grid: &HeightGrid, x: i32, z: i32) {
    // Occasional hedge tufts, never a countryside wall ribbon.
    if (x + z).rem_euclid(9) != 0 {
        return;
    }
    let dir = Dir::ALL[(x.unsigned_abs() as usize + z.unsigned_abs() as usize) % 4];
    let hx = x + dir.dx() * 2;
    let hz = z + dir.dz() * 2;
    if occ.bounds.contains(hx, hz) && grid.is_dry(hx, hz) && occ.kind(hx, hz) == CellKind::Empty {
        occ.set(hx, hz, CellKind::Hedge, false);
    }
}

fn place_wayside_shrine(occ: &mut Occupancy, grid: &HeightGrid, x: i32, z: i32) -> bool {
    for dir in Dir::ALL {
        let sx = x + dir.dx() * 3;
        let sz = z + dir.dz() * 3;
        let rect = Rect::new(sx - 1, sz - 1, sx + 1, sz + 1);
        if occ.bounds.contains(rect.min_x, rect.min_z)
            && occ.bounds.contains(rect.max_x, rect.max_z)
            && grid.rect_is_dry(rect)
            && occ.is_free(rect)
        {
            occ.fill(rect, CellKind::Shrine, true);
            return true;
        }
        if occ.bounds.contains(sx, sz)
            && grid.is_dry(sx, sz)
            && matches!(
                occ.kind(sx, sz),
                CellKind::Empty | CellKind::Green | CellKind::Hedge
            )
        {
            occ.set(sx, sz, CellKind::Shrine, true);
            return true;
        }
    }
    false
}

fn place_roadside_farm(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
) -> bool {
    for dir in Dir::ALL {
        let fx = x + dir.dx() * 8;
        let fz = z + dir.dz() * 6;
        let rect = Rect::new(fx - 5, fz - 4, fx + 5, fz + 4);
        if town.inflate(4).intersects(rect) || keep_out.intersects(rect) {
            continue;
        }
        if !occ.bounds.contains(rect.min_x, rect.min_z)
            || !occ.bounds.contains(rect.max_x, rect.max_z)
        {
            continue;
        }
        if !grid.rect_is_dry(rect) || !occ.is_free(rect) {
            continue;
        }
        let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
        if hi - lo > 5 {
            continue;
        }
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Farm, true);
        return true;
    }
    false
}

fn place_roadside_pasture(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &mut Vec<Scene>,
) -> bool {
    for dir in Dir::ALL {
        let px = x + dir.dx() * 10;
        let pz = z + dir.dz() * 8;
        let rect = Rect::new(px - 6, pz - 5, px + 6, pz + 5);
        if town.inflate(4).intersects(rect) || keep_out.intersects(rect) {
            continue;
        }
        if !occ.bounds.contains(rect.min_x, rect.min_z)
            || !occ.bounds.contains(rect.max_x, rect.max_z)
        {
            continue;
        }
        if !grid.rect_is_dry(rect) || !occ.is_free(rect) {
            continue;
        }
        let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
        if hi - lo > 6 {
            continue;
        }
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Pasture, true);
        scenes.push(Scene {
            kind: SceneKind::Pasture,
            rect,
        });
        return true;
    }
    false
}

fn place_roadside_copse(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &mut Vec<Scene>,
) -> bool {
    for dir in Dir::ALL {
        let ox = x + dir.dx() * 7;
        let oz = z + dir.dz() * 6;
        let rect = Rect::new(ox - 3, oz - 3, ox + 3, oz + 3);
        if town.inflate(4).intersects(rect) || keep_out.intersects(rect) {
            continue;
        }
        if !occ.bounds.contains(rect.min_x, rect.min_z)
            || !occ.bounds.contains(rect.max_x, rect.max_z)
        {
            continue;
        }
        if !grid.rect_is_dry(rect) || !occ.is_free(rect) {
            continue;
        }
        occ.fill(rect, CellKind::Orchard, true);
        scenes.push(Scene {
            kind: SceneKind::Orchard,
            rect,
        });
        return true;
    }
    false
}

fn densify_empty_fields(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    scenes: &mut Vec<Scene>,
) {
    let mut farms = 0;
    let mut pastures = 0;
    let mut copses = 0;
    let mut z = search.min_z + 8;
    while z + 12 < search.max_z {
        let mut x = search.min_x + 8;
        while x + 14 < search.max_x {
            let mix = (x + z).rem_euclid(9);
            if town.inflate(8).contains(x, z) || keep_out.contains(x, z) {
                x += 16;
                continue;
            }
            if !grid.is_dry(x, z) || occ.kind(x, z) != CellKind::Empty {
                x += 16;
                continue;
            }
            if mix == 0 && farms < 14 {
                let rect = Rect::new(x - 5, z - 4, x + 5, z + 4);
                if occ.bounds.contains(rect.min_x, rect.min_z)
                    && occ.bounds.contains(rect.max_x, rect.max_z)
                    && grid.rect_is_dry(rect)
                    && occ.is_free(rect)
                    && !town.inflate(4).intersects(rect)
                    && !keep_out.intersects(rect)
                {
                    occ.fill(rect, CellKind::FarmEdge, false);
                    occ.fill(rect.deflate(1), CellKind::Farm, true);
                    farms += 1;
                }
            } else if mix == 3 && pastures < 8 {
                let rect = Rect::new(x - 6, z - 5, x + 6, z + 5);
                if occ.bounds.contains(rect.min_x, rect.min_z)
                    && occ.bounds.contains(rect.max_x, rect.max_z)
                    && grid.rect_is_dry(rect)
                    && occ.is_free(rect)
                    && !town.inflate(4).intersects(rect)
                    && !keep_out.intersects(rect)
                {
                    occ.fill(rect, CellKind::FarmEdge, false);
                    occ.fill(rect.deflate(1), CellKind::Pasture, true);
                    scenes.push(Scene {
                        kind: SceneKind::Pasture,
                        rect,
                    });
                    pastures += 1;
                }
            } else if mix == 6 && copses < 8 {
                let rect = Rect::new(x - 3, z - 3, x + 3, z + 3);
                if occ.bounds.contains(rect.min_x, rect.min_z)
                    && occ.bounds.contains(rect.max_x, rect.max_z)
                    && grid.rect_is_dry(rect)
                    && occ.is_free(rect)
                    && !town.inflate(4).intersects(rect)
                    && !keep_out.intersects(rect)
                {
                    occ.fill(rect, CellKind::Orchard, true);
                    scenes.push(Scene {
                        kind: SceneKind::Orchard,
                        rect,
                    });
                    copses += 1;
                }
            }
            x += 28;
        }
        z += 14;
    }
}

fn island_wet_sides(grid: &HeightGrid, rect: Rect) -> i32 {
    let north = (rect.min_x..=rect.max_x).any(|x| !grid.is_dry(x, rect.min_z - 1));
    let south = (rect.min_x..=rect.max_x).any(|x| !grid.is_dry(x, rect.max_z + 1));
    let west = (rect.min_z..=rect.max_z).any(|z| !grid.is_dry(rect.min_x - 1, z));
    let east = (rect.min_z..=rect.max_z).any(|z| !grid.is_dry(rect.max_x + 1, z));
    i32::from(north) + i32::from(south) + i32::from(west) + i32::from(east)
}

fn place_island_village(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let w = 20;
    let d = 16;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 6;
    while z + d < search.max_z {
        let mut x = search.min_x + 6;
        while x + w < town.min_x.saturating_sub(4).max(search.min_x + w + 1) {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 10;
            if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if scenes.iter().any(|scene| {
                matches!(
                    scene.kind,
                    SceneKind::Harbour
                        | SceneKind::Manor
                        | SceneKind::Frontier
                        | SceneKind::Gorge
                        | SceneKind::Hamlet
                ) && scene.rect.deflate(2).intersects(rect)
            }) {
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
            if !riverside_yard_free(occ, rect) {
                continue;
            }
            let wet = island_wet_sides(grid, rect);
            if wet < 2 {
                continue;
            }
            let score = wet * 8
                + (town.min_x - rect.max_x).min(40)
                + (rect.min_x * 3 + rect.min_z).rem_euclid(5);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 8;
    }
    let Some(yard) = best else {
        return;
    };
    for zz in yard.min_z..=yard.max_z {
        for xx in yard.min_x..=yard.max_x {
            if riverside_reclaim(occ.kind(xx, zz)) {
                occ.set(xx, zz, CellKind::Green, true);
            }
        }
    }
    for zz in yard.min_z..=yard.max_z {
        for xx in yard.min_x..=yard.max_x {
            if yard.on_edge(xx, zz) {
                occ.set(xx, zz, CellKind::TownWall, true);
            }
        }
    }
    let corners = [
        (yard.min_x, yard.min_z),
        (yard.max_x - 2, yard.min_z),
        (yard.min_x, yard.max_z - 2),
        (yard.max_x - 2, yard.max_z - 2),
    ];
    for (tx, tz) in corners {
        occ.fill(Rect::new(tx, tz, tx + 2, tz + 2), CellKind::TownTower, true);
    }
    let gate_dir = manor_gate_dir(grid, yard);
    paint_manor_gate(occ, yard, gate_dir);
    let inner = yard.deflate(3);
    let a = Rect::new(
        inner.min_x + 1,
        inner.min_z + 1,
        inner.min_x + 8,
        inner.min_z + 7,
    );
    let b = Rect::new(
        inner.max_x - 8,
        inner.max_z - 7,
        inner.max_x - 1,
        inner.max_z - 1,
    );
    let c = Rect::new(
        inner.min_x + 1,
        inner.max_z - 7,
        inner.min_x + 8,
        inner.max_z - 1,
    );
    let _ = force_lot(occ, grid, lots, seed, BuildingKind::Cottage, a, Dir::South);
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Townhouse,
        b,
        Dir::North,
    );
    let _ = force_lot(occ, grid, lots, seed, BuildingKind::Cottage, c, Dir::East);
    scenes.push(Scene {
        kind: SceneKind::Hamlet,
        rect: yard.inflate(SCENE_YARD_MARGIN),
    });
}

fn place_roadside_orchard(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    _search: Rect,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &mut Vec<Scene>,
) -> bool {
    for dir in Dir::ALL {
        let ox = x + dir.dx() * 10;
        let oz = z + dir.dz() * 8;
        let rect = Rect::new(ox - 6, oz - 5, ox + 6, oz + 5);
        if town.inflate(6).intersects(rect) || keep_out.intersects(rect) {
            continue;
        }
        if !occ.bounds.contains(rect.min_x, rect.min_z)
            || !occ.bounds.contains(rect.max_x, rect.max_z)
        {
            continue;
        }
        if !grid.rect_is_dry(rect) || !occ.is_free(rect) {
            continue;
        }
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Orchard, true);
        scenes.push(Scene {
            kind: SceneKind::Orchard,
            rect,
        });
        return true;
    }
    false
}

fn place_roadside_cottage(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &[Scene],
) -> bool {
    let (w, d) = BuildingKind::Cottage.size();
    for dir in Dir::ALL {
        let cx = x + dir.dx() * (w + 3);
        let cz = z + dir.dz() * (d + 3);
        let rect = Rect::new(cx, cz, cx + w - 1, cz + d - 1);
        if town.inflate(6).intersects(rect)
            || keep_out.intersects(rect)
            || landmark_blocked(scenes, rect)
        {
            continue;
        }
        if try_lot_spaced(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Cottage,
            rect,
            dir.opposite(),
        )
        .is_some()
        {
            return true;
        }
    }
    false
}

fn place_roadside_workshop(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &[Scene],
) -> bool {
    let (w, d) = BuildingKind::Blacksmith.size();
    for dir in Dir::ALL {
        let wx = x + dir.dx() * (w + 3);
        let wz = z + dir.dz() * (d + 3);
        let rect = Rect::new(wx, wz, wx + w - 1, wz + d - 1);
        if town.inflate(6).intersects(rect)
            || keep_out.intersects(rect)
            || landmark_blocked(scenes, rect)
        {
            continue;
        }
        if try_lot_spaced(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Blacksmith,
            rect,
            dir.opposite(),
        )
        .is_some()
        {
            return true;
        }
    }
    false
}

fn place_roadside_inn(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &[Scene],
) -> bool {
    let (w, d) = BuildingKind::Tavern.size();
    for dir in Dir::ALL {
        let ix = x + dir.dx() * (w + 2);
        let iz = z + dir.dz() * (d + 2);
        let rect = Rect::new(ix, iz, ix + w - 1, iz + d - 1);
        if town.inflate(6).intersects(rect)
            || keep_out.intersects(rect)
            || landmark_blocked(scenes, rect)
        {
            continue;
        }
        if try_lot_spaced(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Tavern,
            rect,
            dir.opposite(),
        )
        .is_some()
        {
            return true;
        }
    }
    false
}

fn place_roadside_hamlet(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    town: Rect,
    keep_out: Rect,
    x: i32,
    z: i32,
    scenes: &mut Vec<Scene>,
) -> bool {
    for dir in Dir::ALL {
        let hx = x + dir.dx() * 16;
        let hz = z + dir.dz() * 12;
        let yard = Rect::new(hx - 10, hz - 8, hx + 10, hz + 8);
        if town.inflate(8).intersects(yard)
            || keep_out.intersects(yard)
            || landmark_blocked(scenes, yard)
        {
            continue;
        }
        if !occ.bounds.contains(yard.min_x, yard.min_z)
            || !occ.bounds.contains(yard.max_x, yard.max_z)
        {
            continue;
        }
        if !grid.rect_is_dry(yard) {
            continue;
        }
        let mut free = true;
        for zz in yard.min_z..=yard.max_z {
            for xx in yard.min_x..=yard.max_x {
                if !matches!(
                    occ.kind(xx, zz),
                    CellKind::Empty
                        | CellKind::Green
                        | CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Hedge
                        | CellKind::FieldWall
                ) {
                    free = false;
                    break;
                }
            }
            if !free {
                break;
            }
        }
        if !free {
            continue;
        }
        occ.fill(yard, CellKind::Green, false);
        let a = Rect::new(
            yard.min_x + 2,
            yard.min_z + 2,
            yard.min_x + 9,
            yard.min_z + 8,
        );
        let b = Rect::new(
            yard.max_x - 9,
            yard.max_z - 8,
            yard.max_x - 2,
            yard.max_z - 2,
        );
        let south = try_lot(occ, grid, lots, seed, BuildingKind::Cottage, a, Dir::South).is_some();
        let north = try_lot(occ, grid, lots, seed, BuildingKind::Cottage, b, Dir::North).is_some();
        if south || north {
            scenes.push(Scene {
                kind: SceneKind::Hamlet,
                rect: yard,
            });
            return true;
        }
    }
    false
}

fn find_vineyard_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 24;
    let d = 20;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 6;
    while z + d < search.max_z {
        let mut x = search.min_x + 6;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 8;
            if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if scenes.iter().any(|scene| {
                matches!(
                    scene.kind,
                    SceneKind::Manor
                        | SceneKind::Monastery
                        | SceneKind::Cathedral
                        | SceneKind::CathedralClose
                        | SceneKind::MountainFortress
                        | SceneKind::Frontier
                        | SceneKind::PillagerCamp
                ) && scene.rect.deflate(2).intersects(rect)
            }) {
                continue;
            }
            if !manor_yard_free(occ, rect) {
                continue;
            }
            if !grid.rect_is_dry(rect) {
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            if hi - lo > 18 || lo <= grid.sea_level + 2 {
                continue;
            }
            let mean = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let score = mean + (hi - lo) * 8 + rng.gen_range(0, 4);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 6;
    }
    best
}

fn find_manor_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 40;
    let d = 34;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 6;
    while z + d < search.max_z {
        let mut x = search.min_x + 6;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 12;
            if town.inflate(10).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if !manor_yard_free(occ, rect) {
                continue;
            }
            if !grid.rect_is_dry(rect) {
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            if hi - lo > 14 || lo <= grid.sea_level + 2 {
                continue;
            }
            let mean = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let score = mean + rng.gen_range(0, 5);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 10;
    }
    best
}

fn manor_yard_free(occ: &Occupancy, rect: Rect) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if !riverside_reclaim(occ.kind(x, z)) {
                return false;
            }
        }
    }
    true
}

fn manor_gate_dir(grid: &HeightGrid, yard: Rect) -> Dir {
    let (cx, cz) = yard.center();
    let scores = [
        (
            Dir::North,
            grid.mean(cx - 2, yard.min_z, cx + 2, yard.min_z),
        ),
        (
            Dir::South,
            grid.mean(cx - 2, yard.max_z, cx + 2, yard.max_z),
        ),
        (Dir::West, grid.mean(yard.min_x, cz - 2, yard.min_x, cz + 2)),
        (Dir::East, grid.mean(yard.max_x, cz - 2, yard.max_x, cz + 2)),
    ];
    scores
        .into_iter()
        .min_by_key(|(_, h)| *h)
        .map_or(Dir::South, |(dir, _)| dir)
}

fn paint_manor_gate(occ: &mut Occupancy, yard: Rect, dir: Dir) {
    let (cx, cz) = yard.center();
    let (gx, gz) = match dir {
        Dir::North => (cx, yard.min_z),
        Dir::South => (cx, yard.max_z),
        Dir::West => (yard.min_x, cz),
        Dir::East => (yard.max_x, cz),
    };
    let along_x = dir == Dir::North || dir == Dir::South;
    for i in -1..=1 {
        let x = gx + if along_x { i } else { 0 };
        let z = gz + if along_x { 0 } else { i };
        occ.set(x, z, CellKind::TownGate, true);
    }
    if along_x {
        occ.fill(Rect::new(gx - 4, gz, gx - 2, gz), CellKind::TownTower, true);
        occ.fill(Rect::new(gx + 2, gz, gx + 4, gz), CellKind::TownTower, true);
    } else {
        occ.fill(Rect::new(gx, gz - 4, gx, gz - 2), CellKind::TownTower, true);
        occ.fill(Rect::new(gx, gz + 2, gx, gz + 4), CellKind::TownTower, true);
    }
}

fn riverside_reclaim(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Farm
            | CellKind::FarmEdge
            | CellKind::Orchard
            | CellKind::Pasture
            | CellKind::Hedge
            | CellKind::FieldWall
            | CellKind::Eave
            | CellKind::Road
            | CellKind::RoadStairN
            | CellKind::RoadStairS
            | CellKind::RoadStairE
            | CellKind::RoadStairW
            | CellKind::Bridge
            | CellKind::Plaza
    )
}

fn riverside_yard_free(occ: &Occupancy, rect: Rect) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    let mut ok = 0;
    let mut n = 0;
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            n += 1;
            if riverside_reclaim(occ.kind(x, z)) {
                ok += 1;
            }
        }
    }
    n > 0 && ok * 4 >= n * 3
}

/// Hinterland river banks that mill, riverside and toll scenes need.
pub(crate) fn near_river_corridor(grid: &HeightGrid, rect: Rect) -> bool {
    toll_crossing(grid, rect.inflate(12)).is_some()
}

fn origin_salt(search: Rect) -> u64 {
    (search.min_x as u64).wrapping_mul(0x9E37) ^ (search.min_z as u64).rotate_left(11)
}

fn wet_span(grid: &HeightGrid, yard: Rect) -> Dir {
    let mut wet_x = 0;
    let mut wet_z = 0;
    let (cx, cz) = yard.center();
    for x in yard.min_x..=yard.max_x {
        if !grid.is_dry(x, cz) {
            wet_x += 1;
        }
    }
    for z in yard.min_z..=yard.max_z {
        if !grid.is_dry(cx, z) {
            wet_z += 1;
        }
    }
    if wet_x >= wet_z {
        Dir::East
    } else {
        Dir::South
    }
}

fn find_riverside_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 36;
    let d = 48;
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 8;
    while z + d < search.max_z {
        let mut x = search.min_x + 8;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 12;
            if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if landmark_blocked(scenes, rect) {
                continue;
            }
            if !riverside_yard_free(occ, rect) {
                continue;
            }
            let (cx, cz) = rect.center();
            let wet = i32::from(!grid.is_dry(cx, cz))
                + i32::from(!grid.is_dry(rect.min_x + 4, cz))
                + i32::from(!grid.is_dry(rect.max_x - 4, cz))
                + i32::from(!grid.is_dry(cx, rect.min_z + 4))
                + i32::from(!grid.is_dry(cx, rect.max_z - 4));
            let banks = i32::from(grid.is_dry(cx, rect.min_z + 1))
                + i32::from(grid.is_dry(cx, rect.max_z - 1))
                + i32::from(grid.is_dry(rect.min_x + 1, cz))
                + i32::from(grid.is_dry(rect.max_x - 1, cz));
            if wet < 2 || banks < 2 {
                continue;
            }
            let score = wet * 8 + banks * 4 + rng.gen_range(0, 5);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 10;
    }
    best
}

fn find_frontier_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    dir: Dir,
    rng: &mut TownRng,
) -> Option<Rect> {
    let w = 28;
    let d = 22;
    let strip = match dir {
        Dir::East => Rect::new(
            town.max_x + 8,
            town.min_z - 24,
            search.max_x - 4,
            town.max_z + 24,
        ),
        Dir::West => Rect::new(
            search.min_x + 4,
            town.min_z - 24,
            town.min_x - 8,
            town.max_z + 24,
        ),
        Dir::South => Rect::new(
            town.min_x - 24,
            town.max_z + 8,
            town.max_x + 24,
            search.max_z - 4,
        ),
        Dir::North => Rect::new(
            town.min_x - 24,
            search.min_z + 4,
            town.max_x + 24,
            town.min_z - 8,
        ),
    };
    let clipped = Rect::new(
        strip.min_x.max(search.min_x + 6),
        strip.min_z.max(search.min_z + 6),
        strip.max_x.min(search.max_x - 6),
        strip.max_z.min(search.max_z - 6),
    );
    if clipped.width() < w || clipped.depth() < d {
        return None;
    }
    find_site(occ, grid, clipped, town, keep_out, w, d, false, rng)
}

fn place_farmsteads(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut placed = 0;
    let mut z = search.min_z + 4;
    while z + 22 < search.max_z && placed < 6 {
        let mut x = search.min_x + 4;
        while x + 28 < search.max_x && placed < 6 {
            let rect = Rect::new(x, z, x + 26, z + 16);
            x += 30;
            if town.inflate(6).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, 7) || !rng.chance(3, 4) {
                continue;
            }
            occ.fill(rect, CellKind::FarmEdge, false);
            occ.fill(rect.deflate(1), CellKind::Farm, true);
            if let Some(barn) = try_lot(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Barn,
                Rect::new(
                    rect.min_x + 2,
                    rect.min_z + 2,
                    rect.min_x + 14,
                    rect.min_z + 10,
                ),
                Dir::South,
            ) {
                let _ = barn;
            }
            scenes.push(Scene {
                kind: SceneKind::Farmstead,
                rect,
            });
            placed += 1;
        }
        z += 20;
    }
}

fn place_orchard_and_pasture(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    if let Some(rect) = find_site(occ, grid, search, town, keep_out, 18, 14, false, rng) {
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Orchard, true);
        scenes.push(Scene {
            kind: SceneKind::Orchard,
            rect,
        });
    }
    if let Some(rect) = find_site(occ, grid, search, town, keep_out, 20, 16, false, rng) {
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Pasture, true);
        scenes.push(Scene {
            kind: SceneKind::Pasture,
            rect,
        });
    }
}

fn place_extra_orchards_and_pastures(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut orchards = 0;
    while orchards < 2 {
        let Some(rect) = find_site(occ, grid, search, town, keep_out, 18, 14, false, rng) else {
            break;
        };
        if scenes.iter().any(|scene| scene.rect.intersects(rect)) {
            orchards += 1;
            continue;
        }
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Orchard, true);
        scenes.push(Scene {
            kind: SceneKind::Orchard,
            rect,
        });
        orchards += 1;
    }
    let mut pastures = 0;
    while pastures < 2 {
        let Some(rect) = find_site(occ, grid, search, town, keep_out, 20, 16, false, rng) else {
            break;
        };
        if scenes.iter().any(|scene| scene.rect.intersects(rect)) {
            pastures += 1;
            continue;
        }
        occ.fill(rect, CellKind::FarmEdge, false);
        occ.fill(rect.deflate(1), CellKind::Pasture, true);
        scenes.push(Scene {
            kind: SceneKind::Pasture,
            rect,
        });
        pastures += 1;
    }
}

fn place_hamlet(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    palette: PaletteKind,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_site_near_road(occ, grid, search, town, keep_out, 28, 22, rng) else {
        return;
    };
    occ.fill(yard, CellKind::Green, false);
    let cottages = [
        Rect::new(
            yard.min_x + 2,
            yard.min_z + 2,
            yard.min_x + 9,
            yard.min_z + 8,
        ),
        Rect::new(
            yard.min_x + 12,
            yard.min_z + 2,
            yard.min_x + 20,
            yard.min_z + 9,
        ),
        match palette {
            PaletteKind::Spruce => Rect::new(
                yard.min_x + 2,
                yard.min_z + 11,
                yard.min_x + 19,
                yard.min_z + 18,
            ),
            PaletteKind::Sandstone => Rect::new(
                yard.min_x + 2,
                yard.min_z + 12,
                yard.min_x + 10,
                yard.min_z + 19,
            ),
            PaletteKind::Oak | PaletteKind::Mangrove => Rect::new(
                yard.min_x + 2,
                yard.min_z + 12,
                yard.min_x + 11,
                yard.min_z + 19,
            ),
        },
    ];
    let mut any = false;
    for (i, rect) in cottages.into_iter().enumerate() {
        let facing = [Dir::South, Dir::East, Dir::North][i];
        let kind = if i == 2 {
            match palette {
                PaletteKind::Spruce => BuildingKind::Longhouse,
                PaletteKind::Sandstone => BuildingKind::Townhouse,
                PaletteKind::Oak => BuildingKind::Cottage,
                PaletteKind::Mangrove => BuildingKind::StiltHouse,
            }
        } else {
            BuildingKind::Cottage
        };
        if try_lot(occ, grid, lots, seed, kind, rect, facing).is_some() {
            any = true;
        }
    }
    let well = yard.center();
    for dz in -1..=1 {
        for dx in -1..=1 {
            if occ.kind(well.0 + dx, well.1 + dz) == CellKind::Green {
                occ.set(well.0 + dx, well.1 + dz, CellKind::Fountain, true);
            }
        }
    }
    if any {
        scenes.push(Scene {
            kind: SceneKind::Hamlet,
            rect: yard,
        });
    }
}

fn keeper_hut_pads(tower: Rect, w: i32, d: i32) -> [Rect; 8] {
    [
        Rect::new(
            tower.min_x,
            tower.max_z + 2,
            tower.min_x + w - 1,
            tower.max_z + 1 + d,
        ),
        Rect::new(
            tower.max_x - w + 1,
            tower.max_z + 2,
            tower.max_x,
            tower.max_z + 1 + d,
        ),
        Rect::new(
            tower.min_x,
            tower.min_z - 1 - d,
            tower.min_x + w - 1,
            tower.min_z - 2,
        ),
        Rect::new(
            tower.max_x - w + 1,
            tower.min_z - 1 - d,
            tower.max_x,
            tower.min_z - 2,
        ),
        Rect::new(
            tower.max_x + 2,
            tower.min_z,
            tower.max_x + 1 + w,
            tower.min_z + d - 1,
        ),
        Rect::new(
            tower.max_x + 2,
            tower.max_z - d + 1,
            tower.max_x + 1 + w,
            tower.max_z,
        ),
        Rect::new(
            tower.min_x - 1 - w,
            tower.min_z,
            tower.min_x - 2,
            tower.min_z + d - 1,
        ),
        Rect::new(
            tower.min_x - 1 - w,
            tower.max_z - d + 1,
            tower.min_x - 2,
            tower.max_z,
        ),
    ]
}

fn place_keeper_hut(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    tower: Rect,
) -> Option<Rect> {
    for &(w, d) in &[(6, 5), (5, 4), (8, 7)] {
        let mut pads: Vec<Rect> = keeper_hut_pads(tower, w, d).into();
        // Prefer the flatter pad so the hut actually sits on the peak.
        pads.sort_by_key(|pad| {
            if !occ.bounds.contains(pad.min_x, pad.min_z)
                || !occ.bounds.contains(pad.max_x, pad.max_z)
            {
                return i32::MAX;
            }
            let (lo, hi) = grid.range(pad.min_x, pad.min_z, pad.max_x, pad.max_z);
            hi - lo
        });
        for pad in pads {
            if mill_sail_keepout(lots, pad) {
                continue;
            }
            if force_lot(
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
                return Some(pad);
            }
        }
    }
    None
}

fn place_watchtower(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    // Always a 7×7 lot. A wide coastal yard here sits before the harbour
    // is painted and used to steal the quay, cog and mill-sail pads.
    // Inland peak search must not run when a headland already matched,
    // because it consumes hinterland RNG.
    let headland = find_headland_site(occ, grid, search, town, keep_out, 7, 7);
    let Some(rect) =
        headland.or_else(|| find_peak_site(occ, grid, search, town, keep_out, 7, 7, 0, rng))
    else {
        return;
    };
    if try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Watchtower,
        rect,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    let mut scene = rect;
    // Inland only: eaves (battered base / hoarding) and a keeper's hut.
    // Skip both on headlands so the 7×7 tower does not steal the quay.
    if headland.is_none() {
        paint_eaves(occ, rect);
        if let Some(hut) = place_keeper_hut(occ, grid, lots, seed, rect) {
            paint_eaves(occ, hut);
            scene = Rect::new(
                scene.min_x.min(hut.min_x),
                scene.min_z.min(hut.min_z),
                scene.max_x.max(hut.max_x),
                scene.max_z.max(hut.max_z),
            );
        }
    }
    scenes.push(Scene {
        kind: SceneKind::Watchtower,
        rect: scene,
    });
    // Headland towns still need an inland keeper. Salted search so the
    // hinterland RNG (charcoal, mill, quarry) stays on the old stream.
    if headland.is_none() {
        return;
    }
    let mut inland_rng = TownRng::salted(seed, 36, 2);
    let Some(rect) = find_peak_site(occ, grid, search, town, keep_out, 7, 7, 0, &mut inland_rng)
    else {
        return;
    };
    if try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Watchtower,
        rect,
        Dir::South,
    )
    .is_none()
    {
        return;
    }
    paint_eaves(occ, rect);
    let mut inland = rect;
    if let Some(hut) = place_keeper_hut(occ, grid, lots, seed, rect) {
        paint_eaves(occ, hut);
        inland = Rect::new(
            inland.min_x.min(hut.min_x),
            inland.min_z.min(hut.min_z),
            inland.max_x.max(hut.max_x),
            inland.max_z.max(hut.max_z),
        );
    }
    scenes.push(Scene {
        kind: SceneKind::Watchtower,
        rect: inland,
    });
}

fn place_ruin(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_site(occ, grid, search, town, keep_out, 26, 20, true, rng)
        .or_else(|| find_site(occ, grid, search, town, keep_out, 20, 16, true, rng))
    else {
        return;
    };
    occ.fill(yard.inflate(6), CellKind::Green, false);
    occ.fill(yard, CellKind::Green, true);
    let houses = [
        Rect::new(
            yard.min_x + 2,
            yard.min_z + 2,
            yard.min_x + 8,
            yard.min_z + 7,
        ),
        Rect::new(
            yard.min_x + 12,
            yard.min_z + 3,
            yard.min_x + 18,
            yard.min_z + 8,
        ),
        Rect::new(
            yard.min_x + 3,
            yard.min_z + 11,
            yard.min_x + 10,
            yard.min_z + 16,
        ),
        Rect::new(
            yard.max_x - 9,
            yard.max_z - 8,
            yard.max_x - 3,
            yard.max_z - 3,
        ),
    ];
    for house in houses {
        if yard.contains(house.min_x, house.min_z) && yard.contains(house.max_x, house.max_z) {
            occ.fill(house, CellKind::Ruin, true);
        }
    }
    let (cx, cz) = yard.center();
    occ.set(cx, cz, CellKind::Fountain, true);
    for dz in -1i32..=1 {
        for dx in -1i32..=1 {
            if dx.abs() + dz.abs() == 1 && occ.kind(cx + dx, cz + dz) == CellKind::Green {
                occ.set(cx + dx, cz + dz, CellKind::Plaza, true);
            }
        }
    }
    scenes.push(Scene {
        kind: SceneKind::Ruin,
        rect: yard.inflate(6),
    });
}

fn place_monastery(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let Some(yard) = find_site(occ, grid, search, town, keep_out, 34, 30, true, rng) else {
        return;
    };
    occ.fill(yard, CellKind::Green, false);
    occ.fill(yard.deflate(1), CellKind::Hedge, false);
    occ.fill(yard.deflate(2), CellKind::Green, true);
    let nave = Rect::new(
        yard.min_x + 8,
        yard.min_z + 3,
        yard.min_x + 25,
        yard.min_z + 14,
    );
    let cloister = Rect::new(
        yard.min_x + 10,
        yard.min_z + 16,
        yard.min_x + 23,
        yard.min_z + 24,
    );
    occ.fill(cloister, CellKind::Arcade, true);
    occ.fill(cloister.deflate(2), CellKind::Green, true);
    let bell = Rect::new(
        yard.min_x + 3,
        yard.min_z + 3,
        yard.min_x + 7,
        yard.min_z + 7,
    );
    let nave_ok = try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Monastery,
        nave,
        Dir::South,
    )
    .is_some();
    let _ = try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::BellTower,
        bell,
        Dir::South,
    );
    if !nave_ok {
        return;
    }
    let chapter = Rect::new(
        yard.min_x + 25,
        yard.min_z + 16,
        yard.min_x + 33,
        yard.min_z + 22,
    );
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::ChapterHouse,
        chapter,
        Dir::West,
    );
    let scriptorium = Rect::new(
        yard.min_x + 1,
        yard.min_z + 16,
        yard.min_x + 9,
        yard.min_z + 22,
    );
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Scriptorium,
        scriptorium,
        Dir::East,
    );
    let herbs = Rect::new(
        cloister.min_x,
        cloister.max_z + 1,
        cloister.max_x,
        yard.max_z - 1,
    );
    for z in herbs.min_z..=herbs.max_z {
        for x in herbs.min_x..=herbs.max_x {
            if occ.kind(x, z) == CellKind::Green {
                occ.set(x, z, CellKind::HerbGarden, true);
            }
        }
    }
    scenes.push(Scene {
        kind: SceneKind::Monastery,
        rect: yard,
    });
}

fn place_graveyard(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    lots: &[Lot],
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let anchor = lots
        .iter()
        .find(|lot| matches!(lot.kind, BuildingKind::Church | BuildingKind::Monastery))
        .map_or(town, |lot| lot.rect);
    let candidates = [
        Rect::new(
            anchor.max_x + 2,
            anchor.min_z,
            anchor.max_x + 19,
            anchor.min_z + 13,
        ),
        Rect::new(
            anchor.min_x - 19,
            anchor.min_z,
            anchor.min_x - 2,
            anchor.min_z + 13,
        ),
        Rect::new(
            anchor.min_x,
            anchor.max_z + 2,
            anchor.min_x + 17,
            anchor.max_z + 15,
        ),
    ];
    for rect in candidates {
        if !occ.bounds.contains(rect.min_x, rect.min_z)
            || !occ.bounds.contains(rect.max_x, rect.max_z)
        {
            continue;
        }
        if !site_ok(occ, grid, rect, 8) {
            continue;
        }
        if !rng.chance(4, 5) {
            continue;
        }
        paint_graveyard(occ, rect);
        scenes.push(Scene {
            kind: SceneKind::Graveyard,
            rect,
        });
        return;
    }
    if let Some(rect) = find_site(
        occ,
        grid,
        occ.bounds,
        town,
        town.inflate(8),
        18,
        14,
        false,
        rng,
    ) {
        paint_graveyard(occ, rect);
        scenes.push(Scene {
            kind: SceneKind::Graveyard,
            rect,
        });
    }
}

fn paint_graveyard(occ: &mut Occupancy, rect: Rect) {
    occ.fill(rect, CellKind::FieldWall, false);
    occ.fill(rect.deflate(1), CellKind::Grave, true);
    let gate = Rect::new(
        rect.center().0 - 1,
        rect.max_z - 2,
        rect.center().0 + 1,
        rect.max_z,
    );
    occ.fill(gate, CellKind::Lychgate, true);
}

fn place_pillager_camp(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: Rect,
    town: Rect,
    search: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let (tx, tz) = town.center();
    let (cx, cz) = castle.center();
    let dx = (tx - cx).signum();
    let dz = (tz - cz).signum();
    let aim = (
        (tx + dx * 108).clamp(search.min_x + 18, search.max_x - 18),
        (tz + dz * 108).clamp(search.min_z + 18, search.max_z - 18),
    );
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 8;
    while z + 32 < search.max_z {
        let mut x = search.min_x + 8;
        while x + 36 < search.max_x {
            let rect = Rect::new(x, z, x + 34, z + 28);
            x += 16;
            if town.inflate(36).intersects(rect) || castle.inflate(20).intersects(rect) {
                continue;
            }
            if near_settlement(occ, rect, MIN_SETTLEMENT_GAP) {
                continue;
            }
            if !site_ok(occ, grid, rect, 12) {
                continue;
            }
            let (mx, mz) = rect.center();
            let dist_aim = (mx - aim.0).abs() + (mz - aim.1).abs();
            let score = 240 - dist_aim + rng.gen_range(0, 8);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 14;
    }
    let Some(rect) = best else {
        return;
    };
    paint_staked_palisade(occ, rect);
    occ.fill(rect.deflate(1), CellKind::CampCourt, true);
    let face = gate_face_toward(rect, town);
    paint_palisade_gate(occ, rect, face);
    paint_palisade_walk(occ, rect);

    let (_, cz) = rect.center();
    let tent_z0 = match face {
        Dir::South => rect.min_z + 3,
        Dir::North => rect.min_z + 11,
        _ => rect.min_z + 4,
    };
    for row in 0..2 {
        for col in 0..3 {
            let tx = rect.min_x + 4 + col * 7;
            let tz = tent_z0 + row * 7;
            occ.fill(Rect::new(tx, tz, tx + 4, tz + 3), CellKind::Tent, true);
        }
    }
    occ.fill(
        Rect::new(rect.min_x + 4, cz - 1, rect.min_x + 6, cz + 1),
        CellKind::Cage,
        true,
    );

    let outpost = match face {
        Dir::South => Rect::new(
            rect.max_x - 8,
            rect.min_z + 4,
            rect.max_x - 4,
            rect.min_z + 8,
        ),
        Dir::North => Rect::new(
            rect.max_x - 8,
            rect.max_z - 9,
            rect.max_x - 4,
            rect.max_z - 5,
        ),
        Dir::East => Rect::new(
            rect.min_x + 4,
            rect.max_z - 8,
            rect.min_x + 8,
            rect.max_z - 4,
        ),
        Dir::West => Rect::new(
            rect.max_x - 8,
            rect.max_z - 8,
            rect.max_x - 4,
            rect.max_z - 4,
        ),
    };
    paint_siege_yard(occ, rect, face);
    let war = match face {
        Dir::South => Rect::new(
            rect.min_x + 24,
            rect.min_z + 4,
            rect.min_x + 30,
            rect.min_z + 8,
        ),
        Dir::North => Rect::new(
            rect.min_x + 24,
            rect.max_z - 8,
            rect.min_x + 30,
            rect.max_z - 4,
        ),
        Dir::East => Rect::new(
            rect.min_x + 4,
            rect.min_z + 4,
            rect.min_x + 10,
            rect.min_z + 8,
        ),
        Dir::West => Rect::new(
            rect.max_x - 10,
            rect.min_z + 4,
            rect.max_x - 4,
            rect.min_z + 8,
        ),
    };
    occ.fill(war, CellKind::WarTent, true);
    let _ = try_lot(occ, grid, lots, seed, BuildingKind::Outpost, outpost, face);
    scenes.push(Scene {
        kind: SceneKind::PillagerCamp,
        rect,
    });
}

fn hinter_reclaim(kind: CellKind) -> bool {
    riverside_reclaim(kind)
}

/// Keep war camps off riverbanks and coasts so watermills and harbours still
/// find a free 36×48 yard. Riverside yards are 48 deep.
const WAR_SCENE_WET_PAD: i32 = 48;

fn bank_clear(occ: &Occupancy, grid: &HeightGrid, rect: Rect, pad: i32) -> bool {
    if !grid.rect_is_dry(rect) {
        return false;
    }
    for z in (rect.min_z - pad)..=(rect.max_z + pad) {
        for x in (rect.min_x - pad)..=(rect.max_x + pad) {
            if occ.bounds.contains(x, z) && !grid.is_dry(x, z) {
                return false;
            }
        }
    }
    true
}

fn reclaim_ok(occ: &Occupancy, grid: &HeightGrid, rect: Rect, max_relief: i32) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    if !bank_clear(occ, grid, rect, WAR_SCENE_WET_PAD) {
        return false;
    }
    let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
    if hi - lo > max_relief || lo <= grid.sea_level + 1 {
        return false;
    }
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if !hinter_reclaim(occ.kind(x, z)) {
                return false;
            }
        }
    }
    true
}

fn find_reclaim_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    max_relief: i32,
    prefer_high: bool,
    lots: &[Lot],
    scenes: &[Scene],
) -> Option<Rect> {
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 4;
    while z + d < search.max_z {
        let mut x = search.min_x + 4;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 8;
            if town.inflate(10).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if landmark_blocked(scenes, rect) || mill_sail_keepout(lots, rect) {
                continue;
            }
            if !reclaim_ok(occ, grid, rect, max_relief) {
                continue;
            }
            let mean = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            // Hash the pad, do not draw TownRng: a search-step change
            // would otherwise reshuffle every later scene.
            let jitter = (rect.min_x.wrapping_mul(0x9E37) ^ rect.min_z.rotate_left(7))
                .unsigned_abs() as i32
                % 8;
            let score = if prefer_high {
                mean * 3 + (hi - lo) + jitter
            } else {
                mean + jitter
            };
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 8;
    }
    best
}

fn reclaim_yard(occ: &mut Occupancy, rect: Rect) {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if hinter_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
}

/// Wall height of the stronghold war tower (vanilla outpost is ~21).
pub(crate) const WAR_TOWER_H: i32 = 24;

/// Storeys of the ruined-castle keep, measured above ridge floor.
pub(crate) const RUINED_KEEP_H: i32 = 22;

/// Planned pads inside a pillager stronghold yard.
#[derive(Clone, Copy, Debug)]
pub(crate) struct StrongholdLayout {
    pub yard: Rect,
    pub face: Dir,
    pub tower: Rect,
    pub dungeon: Rect,
    pub dungeon_b: Rect,
    pub war: Rect,
    pub smith: Rect,
    pub tents: [Rect; 6],
    pub ballista: Rect,
    pub ram: Rect,
    pub workshop: Rect,
    pub gate_posts: [Rect; 2],
}

/// Geometry of a pillager stronghold, a function of the yard and town.
#[must_use]
pub(crate) fn pillager_stronghold_layout(yard: Rect, town: Rect) -> StrongholdLayout {
    let face = gate_face_toward(yard, town);
    let inner = yard.deflate(3);
    let (cx, cz) = inner.center();
    let tower = match face.opposite() {
        Dir::North => Rect::new(cx - 4, inner.min_z + 3, cx + 4, inner.min_z + 11),
        Dir::South => Rect::new(cx - 4, inner.max_z - 11, cx + 4, inner.max_z - 3),
        Dir::West => Rect::new(inner.min_x + 3, cz - 4, inner.min_x + 11, cz + 4),
        Dir::East => Rect::new(inner.max_x - 11, cz - 4, inner.max_x - 3, cz + 4),
    };
    let (dungeon, dungeon_b, war, smith, workshop, ballista, ram, tents) = match face {
        Dir::South => (
            Rect::new(
                inner.min_x + 3,
                inner.min_z + 14,
                inner.min_x + 11,
                inner.min_z + 20,
            ),
            Rect::new(
                inner.min_x + 3,
                inner.min_z + 22,
                inner.min_x + 11,
                inner.min_z + 28,
            ),
            Rect::new(
                inner.min_x + 14,
                inner.min_z + 14,
                inner.min_x + 22,
                inner.min_z + 20,
            ),
            Rect::new(
                inner.max_x - 16,
                inner.min_z + 14,
                inner.max_x - 4,
                inner.min_z + 23,
            ),
            Rect::new(
                inner.min_x + 8,
                inner.max_z - 16,
                inner.max_x - 8,
                inner.max_z - 4,
            ),
            Rect::new(
                inner.min_x + 10,
                inner.max_z - 14,
                inner.min_x + 20,
                inner.max_z - 8,
            ),
            Rect::new(
                inner.max_x - 22,
                inner.max_z - 14,
                inner.max_x - 10,
                inner.max_z - 8,
            ),
            [
                Rect::new(inner.min_x + 3, cz - 2, inner.min_x + 9, cz + 3),
                Rect::new(inner.min_x + 3, cz + 6, inner.min_x + 9, cz + 11),
                Rect::new(inner.max_x - 9, cz - 2, inner.max_x - 3, cz + 3),
                Rect::new(inner.max_x - 9, cz + 6, inner.max_x - 3, cz + 11),
                Rect::new(inner.min_x + 14, cz - 1, inner.min_x + 20, cz + 4),
                Rect::new(inner.max_x - 20, cz - 1, inner.max_x - 14, cz + 4),
            ],
        ),
        Dir::North => (
            Rect::new(
                inner.max_x - 11,
                inner.max_z - 20,
                inner.max_x - 3,
                inner.max_z - 14,
            ),
            Rect::new(
                inner.max_x - 11,
                inner.max_z - 28,
                inner.max_x - 3,
                inner.max_z - 22,
            ),
            Rect::new(
                inner.max_x - 22,
                inner.max_z - 20,
                inner.max_x - 14,
                inner.max_z - 14,
            ),
            Rect::new(
                inner.min_x + 4,
                inner.max_z - 23,
                inner.min_x + 16,
                inner.max_z - 14,
            ),
            Rect::new(
                inner.min_x + 8,
                inner.min_z + 4,
                inner.max_x - 8,
                inner.min_z + 16,
            ),
            Rect::new(
                inner.min_x + 10,
                inner.min_z + 8,
                inner.min_x + 20,
                inner.min_z + 14,
            ),
            Rect::new(
                inner.max_x - 22,
                inner.min_z + 8,
                inner.max_x - 10,
                inner.min_z + 14,
            ),
            [
                Rect::new(inner.min_x + 3, cz - 11, inner.min_x + 9, cz - 6),
                Rect::new(inner.min_x + 3, cz - 3, inner.min_x + 9, cz + 2),
                Rect::new(inner.max_x - 9, cz - 11, inner.max_x - 3, cz - 6),
                Rect::new(inner.max_x - 9, cz - 3, inner.max_x - 3, cz + 2),
                Rect::new(inner.min_x + 14, cz - 4, inner.min_x + 20, cz + 1),
                Rect::new(inner.max_x - 20, cz - 4, inner.max_x - 14, cz + 1),
            ],
        ),
        Dir::East => (
            Rect::new(
                inner.min_x + 14,
                inner.min_z + 3,
                inner.min_x + 20,
                inner.min_z + 11,
            ),
            Rect::new(
                inner.min_x + 22,
                inner.min_z + 3,
                inner.min_x + 28,
                inner.min_z + 11,
            ),
            Rect::new(
                inner.min_x + 14,
                inner.min_z + 14,
                inner.min_x + 20,
                inner.min_z + 22,
            ),
            Rect::new(
                inner.min_x + 14,
                inner.max_z - 16,
                inner.min_x + 23,
                inner.max_z - 4,
            ),
            Rect::new(
                inner.max_x - 16,
                inner.min_z + 8,
                inner.max_x - 4,
                inner.max_z - 8,
            ),
            Rect::new(
                inner.max_x - 14,
                inner.min_z + 10,
                inner.max_x - 8,
                inner.min_z + 20,
            ),
            Rect::new(
                inner.max_x - 14,
                inner.max_z - 22,
                inner.max_x - 8,
                inner.max_z - 10,
            ),
            [
                Rect::new(cx - 2, inner.min_z + 3, cx + 3, inner.min_z + 9),
                Rect::new(cx + 6, inner.min_z + 3, cx + 11, inner.min_z + 9),
                Rect::new(cx - 2, inner.max_z - 9, cx + 3, inner.max_z - 3),
                Rect::new(cx + 6, inner.max_z - 9, cx + 11, inner.max_z - 3),
                Rect::new(cx - 1, inner.min_z + 14, cx + 4, inner.min_z + 20),
                Rect::new(cx - 1, inner.max_z - 20, cx + 4, inner.max_z - 14),
            ],
        ),
        Dir::West => (
            Rect::new(
                inner.max_x - 20,
                inner.max_z - 11,
                inner.max_x - 14,
                inner.max_z - 3,
            ),
            Rect::new(
                inner.max_x - 28,
                inner.max_z - 11,
                inner.max_x - 22,
                inner.max_z - 3,
            ),
            Rect::new(
                inner.max_x - 20,
                inner.max_z - 22,
                inner.max_x - 14,
                inner.max_z - 14,
            ),
            Rect::new(
                inner.max_x - 23,
                inner.min_z + 4,
                inner.max_x - 14,
                inner.min_z + 16,
            ),
            Rect::new(
                inner.min_x + 4,
                inner.min_z + 8,
                inner.min_x + 16,
                inner.max_z - 8,
            ),
            Rect::new(
                inner.min_x + 8,
                inner.min_z + 10,
                inner.min_x + 14,
                inner.min_z + 20,
            ),
            Rect::new(
                inner.min_x + 8,
                inner.max_z - 22,
                inner.min_x + 14,
                inner.max_z - 10,
            ),
            [
                Rect::new(cx - 3, inner.min_z + 3, cx + 2, inner.min_z + 9),
                Rect::new(cx - 11, inner.min_z + 3, cx - 6, inner.min_z + 9),
                Rect::new(cx - 3, inner.max_z - 9, cx + 2, inner.max_z - 3),
                Rect::new(cx - 11, inner.max_z - 9, cx - 6, inner.max_z - 3),
                Rect::new(cx - 4, inner.min_z + 14, cx + 1, inner.min_z + 20),
                Rect::new(cx - 4, inner.max_z - 20, cx + 1, inner.max_z - 14),
            ],
        ),
    };
    let (gx, gz) = match face {
        Dir::North => (cx, yard.min_z),
        Dir::South => (cx, yard.max_z),
        Dir::West => (yard.min_x, cz),
        Dir::East => (yard.max_x, cz),
    };
    let gate_posts = match face {
        Dir::North | Dir::South => [
            Rect::new(gx - 8, gz - 2, gx - 4, gz + 2),
            Rect::new(gx + 4, gz - 2, gx + 8, gz + 2),
        ],
        Dir::East | Dir::West => [
            Rect::new(gx - 2, gz - 8, gx + 2, gz - 4),
            Rect::new(gx - 2, gz + 4, gx + 2, gz + 8),
        ],
    };
    StrongholdLayout {
        yard,
        face,
        tower,
        dungeon,
        dungeon_b,
        war,
        smith,
        tents,
        ballista,
        ram,
        workshop,
        gate_posts,
    }
}

fn place_pillager_stronghold(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: Rect,
    town: Rect,
    search: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let keep_out = castle.inflate(16);
    let Some(yard) = find_reclaim_site(
        occ, grid, search, town, keep_out, 64, 52, 48, true, lots, scenes,
    )
    .or_else(|| {
        find_reclaim_site(
            occ, grid, search, town, keep_out, 56, 48, 56, true, lots, scenes,
        )
    })
    .or_else(|| {
        let mut peak_rng = TownRng::salted(seed, 0x57A7_3700, origin_salt(search));
        find_peak_site(occ, grid, search, town, keep_out, 56, 48, 2, &mut peak_rng)
            .filter(|rect| bank_clear(occ, grid, *rect, WAR_SCENE_WET_PAD))
    }) else {
        return;
    };
    if landmark_blocked(scenes, yard) || mill_sail_keepout(lots, yard) {
        return;
    }
    reclaim_yard(occ, yard);
    occ.fill(yard, CellKind::Green, true);
    let layout = pillager_stronghold_layout(yard, town);
    paint_stronghold_occupancy(occ, &layout);
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Watchtower,
        layout.tower,
        layout.face,
    );
    paint_eaves(occ, layout.tower);
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Blacksmith,
        layout.smith,
        layout.face,
    );
    scenes.push(Scene {
        kind: SceneKind::PillagerStronghold,
        rect: yard,
    });
}

fn paint_stronghold_occupancy(occ: &mut Occupancy, layout: &StrongholdLayout) {
    paint_stronghold_palisade(occ, layout.yard);
    paint_palisade_gate(occ, layout.yard, layout.face);
    paint_palisade_walk(occ, layout.yard);
    fill_war_skip_building(occ, layout.dungeon, CellKind::Cage);
    fill_war_skip_building(occ, layout.dungeon_b, CellKind::Cage);
    fill_war_skip_building(occ, layout.war, CellKind::WarTent);
    fill_war_skip_building(
        occ,
        Rect::new(
            layout.smith.min_x,
            layout.smith.max_z + 1,
            layout.smith.max_x,
            (layout.smith.max_z + 3).min(layout.yard.max_z - 2),
        ),
        CellKind::BarnYard,
    );
    for tent in layout.tents {
        if tent.intersects(layout.tower)
            || tent.intersects(layout.dungeon)
            || tent.intersects(layout.dungeon_b)
            || tent.intersects(layout.smith)
            || tent.intersects(layout.war)
        {
            continue;
        }
        fill_war_skip_building(occ, tent, CellKind::Tent);
    }
    fill_war_skip_building(occ, layout.workshop, CellKind::CampCourt);
    fill_war_skip_building(occ, layout.ballista, CellKind::SiegeTreb);
    fill_war_skip_building(occ, layout.ram, CellKind::SiegeRam);
    let (tcx, tcz) = layout.tower.center();
    let (gx, gz) = match layout.face {
        Dir::North => (tcx, layout.yard.min_z),
        Dir::South => (tcx, layout.yard.max_z),
        Dir::West => (layout.yard.min_x, tcz),
        Dir::East => (layout.yard.max_x, tcz),
    };
    paint_camp_path(occ, gx, gz, tcx, tcz);
    let (sx, sz) = layout.smith.center();
    paint_camp_path(occ, tcx, tcz, sx, sz);
    let (dx, dz) = layout.dungeon.center();
    paint_camp_path(occ, tcx, tcz, dx, dz);
    let (wx, wz) = layout.workshop.center();
    paint_camp_path(occ, tcx, tcz, wx, wz);
    let loot = Rect::new(tcx - 1, tcz + 5, tcx + 1, tcz + 7);
    if !loot.intersects(layout.tower) {
        fill_war_skip_building(occ, loot, CellKind::LootPile);
    }
    for post in layout.gate_posts {
        fill_war_skip_building(occ, post, CellKind::WatchPost);
    }
    paint_stronghold_posts(occ, layout.yard);
}

fn fill_war_skip_building(occ: &mut Occupancy, rect: Rect, kind: CellKind) {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if occ.kind(x, z) == CellKind::Building {
                continue;
            }
            occ.set(x, z, kind, true);
        }
    }
}

fn paint_camp_path(occ: &mut Occupancy, x0: i32, z0: i32, x1: i32, z1: i32) {
    for (x, z) in bresenham(x0, z0, x1, z1) {
        for dz in -1..=1 {
            for dx in -1..=1 {
                let nx = x + dx;
                let nz = z + dz;
                if matches!(
                    occ.kind(nx, nz),
                    CellKind::Green | CellKind::CampCourt | CellKind::Empty
                ) {
                    occ.set(nx, nz, CellKind::CampCourt, true);
                }
            }
        }
    }
}

fn paint_stronghold_palisade(occ: &mut Occupancy, yard: Rect) {
    let cut = 6;
    let verts = [
        (yard.min_x + cut, yard.min_z),
        (yard.max_x - cut, yard.min_z),
        (yard.max_x, yard.min_z + cut),
        (yard.max_x, yard.max_z - cut),
        (yard.max_x - cut, yard.max_z),
        (yard.min_x + cut, yard.max_z),
        (yard.min_x, yard.max_z - cut),
        (yard.min_x, yard.min_z + cut),
    ];
    occ.stroke_poly(&verts, 1, CellKind::Palisade, true);
    let bastions = [
        Rect::new(yard.min_x, yard.min_z, yard.min_x + 3, yard.min_z + 3),
        Rect::new(yard.max_x - 3, yard.min_z, yard.max_x, yard.min_z + 3),
        Rect::new(yard.min_x, yard.max_z - 3, yard.min_x + 3, yard.max_z),
        Rect::new(yard.max_x - 3, yard.max_z - 3, yard.max_x, yard.max_z),
    ];
    for bastion in bastions {
        occ.fill(bastion, CellKind::WatchPost, true);
    }
}

fn paint_stronghold_posts(occ: &mut Occupancy, yard: Rect) {
    let walk = yard.deflate(1);
    for &(x, z) in &[
        (walk.min_x + 8, walk.min_z),
        (walk.max_x - 8, walk.min_z),
        (walk.min_x + 8, walk.max_z),
        (walk.max_x - 8, walk.max_z),
        (walk.min_x, walk.min_z + 10),
        (walk.max_x, walk.min_z + 10),
    ] {
        if matches!(occ.kind(x, z), CellKind::PalisadeWalk | CellKind::Palisade) {
            occ.set(x, z, CellKind::WatchPost, true);
        }
    }
}

/// Standing ruined-castle tower: round or square, roofed / split / stump.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RuinTowerPad {
    pub cx: i32,
    pub cz: i32,
    pub radius: i32,
    pub round: bool,
    pub roofed: bool,
    pub split: bool,
}

impl RuinTowerPad {
    #[must_use]
    pub fn rect(self) -> Rect {
        Rect::new(
            self.cx - self.radius,
            self.cz - self.radius,
            self.cx + self.radius,
            self.cz + self.radius,
        )
    }

    #[must_use]
    pub fn contains(self, x: i32, z: i32) -> bool {
        if self.round {
            dist2(x, z, self.cx, self.cz) <= i64::from(self.radius * self.radius)
        } else {
            self.rect().contains(x, z)
        }
    }

    #[must_use]
    pub fn on_shell(self, x: i32, z: i32) -> bool {
        if self.round {
            let d2 = dist2(x, z, self.cx, self.cz);
            let outer = i64::from(self.radius * self.radius);
            let inner = i64::from((self.radius - 1).max(0) * (self.radius - 1).max(0));
            d2 <= outer && d2 >= inner
        } else {
            self.rect().on_edge(x, z)
        }
    }

    /// Split towers drop the two courtyard-facing sides.
    #[must_use]
    pub fn shell_open(self, x: i32, z: i32) -> bool {
        if !self.split {
            return false;
        }
        x >= self.cx && z >= self.cz
    }
}

/// Fallen drum of a toppled tower, a thick segment across the yard.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToppledDrum {
    pub ax: i32,
    pub az: i32,
    pub bx: i32,
    pub bz: i32,
    pub radius: i32,
}

impl ToppledDrum {
    #[must_use]
    pub fn contains(self, x: i32, z: i32) -> bool {
        dist2_to_segment(x, z, self.ax, self.az, self.bx, self.bz)
            <= i64::from(self.radius * self.radius + 1)
    }
}

/// Readable ruined-castle masses. Geometry is a function of the yard only.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RuinedCastleLayout {
    pub yard: Rect,
    pub verts: [(i32, i32); 8],
    pub keep: Rect,
    pub shear: Rect,
    pub towers: [RuinTowerPad; 6],
    pub toppled: ToppledDrum,
    pub chapel: Rect,
    pub hall: Rect,
    pub gatehouse: Rect,
    pub well: Rect,
    pub shells: [Rect; 3],
    pub breaches: [Rect; 3],
}

/// Octagon, keep, towers, chapel, hall, gatehouse and a fallen drum.
#[must_use]
pub(crate) fn ruined_castle_layout(yard: Rect) -> RuinedCastleLayout {
    let cut = 22;
    let verts = [
        (yard.min_x + cut, yard.min_z + 2),
        (yard.max_x - cut, yard.min_z + 2),
        (yard.max_x - 2, yard.min_z + cut),
        (yard.max_x - 2, yard.max_z - cut),
        (yard.max_x - cut, yard.max_z - 2),
        (yard.min_x + cut, yard.max_z - 2),
        (yard.min_x + 2, yard.max_z - cut),
        (yard.min_x + 2, yard.min_z + cut),
    ];
    let (cx, cz) = yard.center();
    let keep = Rect::new(
        yard.max_x - 44,
        yard.max_z - 40,
        yard.max_x - 16,
        yard.max_z - 16,
    );
    let shear = Rect::new(
        keep.min_x - 12,
        keep.min_z - 12,
        keep.min_x + 8,
        keep.min_z + 8,
    );
    let towers = [
        RuinTowerPad {
            cx: yard.min_x + 10,
            cz: yard.min_z + 10,
            radius: 6,
            round: true,
            roofed: true,
            split: false,
        },
        RuinTowerPad {
            cx: yard.min_x + 10,
            cz: yard.max_z - 10,
            radius: 5,
            round: false,
            roofed: false,
            split: false,
        },
        RuinTowerPad {
            cx,
            cz: yard.min_z + 8,
            radius: 5,
            round: true,
            roofed: false,
            split: true,
        },
        RuinTowerPad {
            cx: yard.max_x - 10,
            cz,
            radius: 5,
            round: false,
            roofed: false,
            split: false,
        },
        RuinTowerPad {
            cx: yard.min_x + 8,
            cz,
            radius: 5,
            round: true,
            roofed: false,
            split: false,
        },
        RuinTowerPad {
            cx: yard.max_x - 12,
            cz: yard.min_z + 12,
            radius: 6,
            round: true,
            roofed: false,
            split: true,
        },
    ];
    let toppled = ToppledDrum {
        ax: yard.max_x - 18,
        az: yard.min_z + 22,
        bx: cx - 4,
        bz: cz + 16,
        radius: 5,
    };
    let chapel = Rect::new(yard.min_x + 28, cz - 7, yard.min_x + 52, cz + 6);
    let hall = Rect::new(
        keep.min_x - 8,
        keep.min_z - 18,
        keep.max_x - 4,
        keep.min_z - 5,
    );
    let gatehouse = Rect::new(cx - 10, yard.max_z - 12, cx + 10, yard.max_z - 1);
    let well = Rect::new(cx - 2, cz - 2, cx + 2, cz + 2);
    let shells = [
        Rect::new(cx + 14, cz - 18, cx + 24, cz - 10),
        Rect::new(
            yard.min_x + 30,
            yard.min_z + 28,
            yard.min_x + 40,
            yard.min_z + 36,
        ),
        Rect::new(cx - 28, yard.max_z - 36, cx - 18, yard.max_z - 28),
    ];
    let breaches = [
        Rect::new(yard.min_x, cz - 6, yard.min_x + 6, cz + 6),
        Rect::new(yard.max_x - 6, cz + 14, yard.max_x, cz + 26),
        Rect::new(cx - 28, yard.min_z, cx - 16, yard.min_z + 5),
    ];
    RuinedCastleLayout {
        yard,
        verts,
        keep,
        shear,
        towers,
        toppled,
        chapel,
        hall,
        gatehouse,
        well,
        shells,
        breaches,
    }
}

/// Which ruined-castle mass occupies this column.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RuinFeature {
    KeepShear,
    Toppled,
    Tower(RuinTowerPad),
    Chapel,
    Hall,
    Gatehouse,
    Shell(Rect),
    Curtain { inner: bool, breach: bool },
    Rubble,
}

impl RuinedCastleLayout {
    #[must_use]
    pub fn feature_at(self, x: i32, z: i32) -> Option<RuinFeature> {
        if self.keep.contains(x, z) {
            return None;
        }
        if let Some(&tower) = self.towers.iter().find(|t| t.contains(x, z)) {
            return Some(RuinFeature::Tower(tower));
        }
        if self.toppled.contains(x, z) {
            return Some(RuinFeature::Toppled);
        }
        if self.gatehouse.contains(x, z) {
            return Some(RuinFeature::Gatehouse);
        }
        if self.chapel.contains(x, z) {
            return Some(RuinFeature::Chapel);
        }
        if self.hall.contains(x, z) {
            return Some(RuinFeature::Hall);
        }
        if self.shear.contains(x, z) {
            return Some(RuinFeature::KeepShear);
        }
        if let Some(&shell) = self.shells.iter().find(|s| s.contains(x, z)) {
            return Some(RuinFeature::Shell(shell));
        }
        let on_curtain = near_poly_edge(x, z, &self.verts, 1);
        if on_curtain {
            let inner = point_in_poly(x, z, &self.verts);
            let breach = self.breaches.iter().any(|b| b.contains(x, z));
            return Some(RuinFeature::Curtain { inner, breach });
        }
        Some(RuinFeature::Rubble)
    }

    #[must_use]
    pub fn near_wall(self, x: i32, z: i32) -> bool {
        if near_poly_edge(x, z, &self.verts, 3) {
            return true;
        }
        if self.toppled.contains(x, z)
            || self
                .towers
                .iter()
                .any(|t| dist2(x, z, t.cx, t.cz) <= i64::from((t.radius + 3) * (t.radius + 3)))
        {
            return true;
        }
        self.chapel.inflate(2).contains(x, z)
            || self.hall.inflate(2).contains(x, z)
            || self.gatehouse.inflate(2).contains(x, z)
            || self.shear.inflate(2).contains(x, z)
            || self.shells.iter().any(|s| s.inflate(2).contains(x, z))
    }
}

fn place_ruined_castle(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    scenes: &mut Vec<Scene>,
) {
    let keep_out = keep_out.inflate(8);
    let Some(yard) = find_reclaim_site(
        occ, grid, search, town, keep_out, 128, 128, 72, true, lots, scenes,
    )
    .or_else(|| {
        find_reclaim_site(
            occ, grid, search, town, keep_out, 128, 132, 96, true, lots, scenes,
        )
    })
    .or_else(|| {
        find_reclaim_site(
            occ, grid, search, town, keep_out, 132, 128, 96, true, lots, scenes,
        )
    })
    .or_else(|| {
        find_reclaim_site(
            occ, grid, search, town, keep_out, 128, 128, 110, false, lots, scenes,
        )
    }) else {
        return;
    };
    if landmark_blocked(scenes, yard) || mill_sail_keepout(lots, yard) {
        return;
    }
    reclaim_yard(occ, yard);
    occ.fill(yard, CellKind::Green, true);
    let layout = ruined_castle_layout(yard);
    let _ = force_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Outpost,
        layout.keep,
        Dir::South,
    );
    paint_ruined_castle_occupancy(occ, &layout);
    scenes.push(Scene {
        kind: SceneKind::RuinedCastle,
        rect: yard,
    });
}

fn paint_ruined_castle_occupancy(occ: &mut Occupancy, layout: &RuinedCastleLayout) {
    occ.stroke_poly(&layout.verts, 1, CellKind::Ruin, true);
    for breach in layout.breaches {
        for z in breach.min_z..=breach.max_z {
            for x in breach.min_x..=breach.max_x {
                if occ.kind(x, z) == CellKind::Ruin {
                    occ.set(x, z, CellKind::Green, true);
                }
            }
        }
    }
    for tower in layout.towers {
        paint_ruin_tower_foot(occ, tower);
    }
    paint_toppled_drum(occ, layout);
    paint_ruin_ring(occ, layout.chapel);
    paint_ruin_ring(occ, layout.hall);
    fill_war_skip_building(occ, layout.gatehouse, CellKind::Ruin);
    for shell in layout.shells {
        paint_ruin_ring(occ, shell);
    }
    paint_keep_shear(occ, layout);
    fill_war_skip_building(occ, layout.well, CellKind::Well);
    paint_wall_rubble_drifts(occ, layout);
}

fn paint_ruin_tower_foot(occ: &mut Occupancy, tower: RuinTowerPad) {
    let r = tower.rect();
    for z in r.min_z..=r.max_z {
        for x in r.min_x..=r.max_x {
            if occ.kind(x, z) == CellKind::Building || !tower.contains(x, z) {
                continue;
            }
            if tower.roofed || tower.on_shell(x, z) {
                if tower.shell_open(x, z) && tower.on_shell(x, z) {
                    occ.set(x, z, CellKind::Green, true);
                } else {
                    occ.set(x, z, CellKind::Ruin, true);
                }
            } else if tower.on_shell(x, z) {
                occ.set(x, z, CellKind::Ruin, true);
            }
        }
    }
}

fn paint_ruin_ring(occ: &mut Occupancy, rect: Rect) {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if occ.kind(x, z) == CellKind::Building {
                continue;
            }
            if rect.on_edge(x, z) {
                occ.set(x, z, CellKind::Ruin, true);
            }
        }
    }
}

fn paint_keep_shear(occ: &mut Occupancy, layout: &RuinedCastleLayout) {
    let shear = layout.shear;
    for z in shear.min_z..=shear.max_z {
        for x in shear.min_x..=shear.max_x {
            if occ.kind(x, z) == CellKind::Building || layout.keep.contains(x, z) {
                continue;
            }
            occ.set(x, z, CellKind::Ruin, true);
        }
    }
}

fn paint_toppled_drum(occ: &mut Occupancy, layout: &RuinedCastleLayout) {
    let drum = layout.toppled;
    let r = drum.radius + 1;
    let min_x = drum.ax.min(drum.bx) - r;
    let max_x = drum.ax.max(drum.bx) + r;
    let min_z = drum.az.min(drum.bz) - r;
    let max_z = drum.az.max(drum.bz) + r;
    for z in min_z..=max_z {
        for x in min_x..=max_x {
            if !layout.yard.contains(x, z) || occ.kind(x, z) == CellKind::Building {
                continue;
            }
            if layout.keep.contains(x, z) {
                continue;
            }
            if drum.contains(x, z) {
                occ.set(x, z, CellKind::Ruin, true);
            }
        }
    }
}

fn paint_wall_rubble_drifts(occ: &mut Occupancy, layout: &RuinedCastleLayout) {
    for z in layout.yard.min_z..=layout.yard.max_z {
        for x in layout.yard.min_x..=layout.yard.max_x {
            if occ.kind(x, z) != CellKind::Green {
                continue;
            }
            if layout.keep.contains(x, z) || layout.well.contains(x, z) {
                continue;
            }
            if !layout.near_wall(x, z) {
                continue;
            }
            let mix = (x.wrapping_mul(13) + z.wrapping_mul(7)).unsigned_abs();
            if mix % 5 == 0 {
                occ.set(x, z, CellKind::Ruin, true);
            }
        }
    }
}

fn gate_face_toward(rect: Rect, town: Rect) -> Dir {
    let (tx, tz) = town.center();
    let (cx, cz) = rect.center();
    if (tx - cx).abs() >= (tz - cz).abs() {
        if tx >= cx { Dir::East } else { Dir::West }
    } else if tz >= cz {
        Dir::South
    } else {
        Dir::North
    }
}

fn paint_staked_palisade(occ: &mut Occupancy, rect: Rect) {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if !rect.on_edge(x, z) {
                continue;
            }
            let along = if x == rect.min_x || x == rect.max_x {
                z
            } else {
                x
            };
            if along % 2 == 0 {
                occ.set(x, z, CellKind::Palisade, true);
            }
        }
    }
}

fn paint_palisade_walk(occ: &mut Occupancy, rect: Rect) {
    let inner = rect.deflate(1);
    for z in inner.min_z..=inner.max_z {
        for x in inner.min_x..=inner.max_x {
            if inner.on_edge(x, z) && occ.kind(x, z) == CellKind::CampCourt {
                occ.set(x, z, CellKind::PalisadeWalk, true);
            }
        }
    }
}

fn paint_palisade_gate(occ: &mut Occupancy, rect: Rect, face: Dir) {
    let (cx, cz) = rect.center();
    match face {
        Dir::North => {
            for x in cx - 1..=cx + 1 {
                occ.set(x, rect.min_z, CellKind::PalisadeGate, true);
            }
        }
        Dir::South => {
            for x in cx - 1..=cx + 1 {
                occ.set(x, rect.max_z, CellKind::PalisadeGate, true);
            }
        }
        Dir::West => {
            for z in cz - 1..=cz + 1 {
                occ.set(rect.min_x, z, CellKind::PalisadeGate, true);
            }
        }
        Dir::East => {
            for z in cz - 1..=cz + 1 {
                occ.set(rect.max_x, z, CellKind::PalisadeGate, true);
            }
        }
    }
}

fn paint_siege_yard(occ: &mut Occupancy, rect: Rect, face: Dir) {
    let inner = rect.deflate(2);
    let yard = match face {
        Dir::South => Rect::new(
            inner.min_x + 1,
            inner.max_z - 7,
            inner.max_x - 1,
            inner.max_z,
        ),
        Dir::North => Rect::new(
            inner.min_x + 1,
            inner.min_z,
            inner.max_x - 1,
            inner.min_z + 7,
        ),
        Dir::East => Rect::new(
            inner.max_x - 7,
            inner.min_z + 1,
            inner.max_x,
            inner.max_z - 1,
        ),
        Dir::West => Rect::new(
            inner.min_x,
            inner.min_z + 1,
            inner.min_x + 7,
            inner.max_z - 1,
        ),
    };
    occ.fill(yard, CellKind::CampCourt, true);
    match face {
        Dir::South | Dir::North => {
            let z0 = if face == Dir::South {
                yard.max_z - 3
            } else {
                yard.min_z + 1
            };
            occ.fill(
                Rect::new(yard.min_x + 2, z0, yard.min_x + 9, z0 + 2),
                CellKind::SiegeTreb,
                true,
            );
            occ.fill(
                Rect::new(yard.min_x + 12, z0, yard.min_x + 17, z0 + 2),
                CellKind::SiegeRam,
                true,
            );
            for x in (yard.min_x + 20..yard.max_x).step_by(3) {
                occ.set(x, z0 + 1, CellKind::SiegeLadder, true);
            }
        }
        Dir::East | Dir::West => {
            let x0 = if face == Dir::East {
                yard.max_x - 3
            } else {
                yard.min_x + 1
            };
            occ.fill(
                Rect::new(x0, yard.min_z + 2, x0 + 2, yard.min_z + 9),
                CellKind::SiegeTreb,
                true,
            );
            occ.fill(
                Rect::new(x0, yard.min_z + 12, x0 + 2, yard.min_z + 17),
                CellKind::SiegeRam,
                true,
            );
            for z in (yard.min_z + 20..yard.max_z).step_by(3) {
                occ.set(x0 + 1, z, CellKind::SiegeLadder, true);
            }
        }
    }
}

const MILL_BLADE_LEN: i32 = 10;
/// Clear disc around the hub so spinning sails never hit a house or tree.
pub const MILL_SAIL_RADIUS: i32 = 11;

fn place_edge_mills(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &[Scene],
) {
    let mut placed = 0;
    if let Some(peak) = find_peak_site(occ, grid, search, town.inflate(8), keep_out, 7, 7, 0, rng)
        && try_mill_site(occ, grid, lots, seed, peak, scenes)
    {
        placed += 1;
    }
    let ring = town.inflate(16);
    let mut z = ring.min_z;
    while z <= ring.max_z && placed < 3 {
        let mut x = ring.min_x;
        while x <= ring.max_x && placed < 3 {
            let on_edge = x == ring.min_x || x == ring.max_x || z == ring.min_z || z == ring.max_z;
            x += 10;
            if !on_edge || town.contains(x, z) || keep_out.contains(x, z) {
                continue;
            }
            let rect = Rect::new(x - 3, z - 3, x + 3, z + 3);
            if !search.contains(rect.min_x, rect.min_z) || !search.contains(rect.max_x, rect.max_z)
            {
                continue;
            }
            if rng.chance(1, 2) && try_mill_site(occ, grid, lots, seed, rect, scenes) {
                placed += 1;
            }
            if placed >= 2 {
                break;
            }
        }
        z += 10;
    }
    if placed == 0 {
        let fallback = Rect::new(
            town.max_x + 8,
            town.min_z + 8,
            town.max_x + 14,
            town.min_z + 14,
        );
        let _ = try_mill_site(occ, grid, lots, seed, fallback, scenes);
    }
}

fn place_ridge_mills(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &[Scene],
) {
    let mut candidates = Vec::new();
    let mut z = search.min_z + 8;
    while z + 7 < search.max_z {
        let mut x = search.min_x + 8;
        while x + 7 < search.max_x {
            let rect = Rect::new(x, z, x + 6, z + 6);
            x += 14;
            if town.inflate(14).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, 12) {
                continue;
            }
            let h = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            candidates.push((h + rng.gen_range(0, 4), rect));
        }
        z += 14;
    }
    candidates.sort_by_key(|(h, _)| std::cmp::Reverse(*h));
    let mut placed = 0;
    for (_, rect) in candidates {
        if placed >= 3 {
            break;
        }
        if try_mill_site(occ, grid, lots, seed, rect, scenes) {
            placed += 1;
        }
    }
}

fn place_ridge_mill_scene(grid: &HeightGrid, lots: &[Lot], scenes: &mut Vec<Scene>) {
    if scenes
        .iter()
        .any(|scene| scene.kind == SceneKind::RidgeMill)
    {
        return;
    }
    let Some(mill) = lots
        .iter()
        .filter(|lot| lot.kind == BuildingKind::Windmill)
        .max_by_key(|lot| {
            grid.mean(
                lot.rect.min_x,
                lot.rect.min_z,
                lot.rect.max_x,
                lot.rect.max_z,
            )
        })
    else {
        return;
    };
    scenes.push(Scene {
        kind: SceneKind::RidgeMill,
        rect: mill.rect.inflate(MILL_SAIL_RADIUS),
    });
}

fn place_lumber_camp(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let mut blocked = keep_out;
    let mut found = None;
    for _ in 0..8 {
        let Some(rect) = find_site(occ, grid, search, town, blocked, 22, 16, true, rng) else {
            break;
        };
        if landmark_blocked(scenes, rect) {
            blocked = union_scene_rect(blocked, rect.inflate(8));
            continue;
        }
        found = Some(rect);
        break;
    }
    let Some(rect) = found else {
        return;
    };
    occ.fill(rect, CellKind::Green, false);
    scenes.push(Scene {
        kind: SceneKind::LumberCamp,
        rect,
    });
    let (w, d) = BuildingKind::Cottage.size();
    let cottage_a = Rect::new(
        rect.min_x + 2,
        rect.min_z + 2,
        rect.min_x + 1 + w,
        rect.min_z + 1 + d,
    );
    let cottage_b = Rect::new(
        rect.max_x - w - 1,
        rect.max_z - d - 1,
        rect.max_x - 2,
        rect.max_z - 2,
    );
    let _ = try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Cottage,
        cottage_a,
        Dir::South,
    );
    let _ = try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Cottage,
        cottage_b,
        Dir::North,
    );
}

fn try_mill_site(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    rect: Rect,
    scenes: &[Scene],
) -> bool {
    if !grid.rect_is_dry(rect) {
        return false;
    }
    let (cx, cz) = rect.center();
    if !occ
        .bounds
        .contains(cx - MILL_SAIL_RADIUS, cz - MILL_SAIL_RADIUS)
        || !occ
            .bounds
            .contains(cx + MILL_SAIL_RADIUS, cz + MILL_SAIL_RADIUS)
    {
        return false;
    }
    if mill_disc_blocked(occ, grid, lots, cx, cz, None) {
        return false;
    }
    if mill_crop_keepout(scenes, cx, cz) {
        return false;
    }
    if try_lot(
        occ,
        grid,
        lots,
        seed,
        BuildingKind::Windmill,
        rect,
        Dir::South,
    )
    .is_none()
    {
        return false;
    }
    reserve_sail_disc(occ, cx, cz, rect);
    true
}

fn mill_disc_blocked(
    occ: &Occupancy,
    grid: &HeightGrid,
    lots: &[Lot],
    cx: i32,
    cz: i32,
    skip: Option<u16>,
) -> bool {
    for dz in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
        for dx in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
            if !mill_sail_covers(dx, dz) {
                continue;
            }
            let x = cx + dx;
            let z = cz + dz;
            if mill_keepout(occ.kind(x, z), occ.lot(x, z), skip) {
                return true;
            }
            if !grid.is_dry(x, z) {
                return true;
            }
            if lots.iter().any(|lot| {
                if Some(lot.id) == skip {
                    return false;
                }
                if lot.kind == BuildingKind::Windmill {
                    let (ox, oz) = lot.rect.center();
                    let gap = MILL_SAIL_RADIUS * 2 + 2;
                    (cx - ox).abs().max((cz - oz).abs()) <= gap
                } else {
                    lot.rect.inflate(1).contains(x, z)
                }
            }) {
                return true;
            }
        }
    }
    // Diagonal X-blade tips sit outside the r=11 disc (√200 ≈ 14).
    mill_blade_tips(cx, cz).iter().any(|&(x, z)| {
        mill_keepout(occ.kind(x, z), occ.lot(x, z), skip)
            || !grid.is_dry(x, z)
            || lots.iter().any(|lot| {
                Some(lot.id) != skip
                    && lot.kind != BuildingKind::Windmill
                    && lot.rect.inflate(1).contains(x, z)
            })
    })
}

fn mill_blade_tips(cx: i32, cz: i32) -> [(i32, i32); 4] {
    [
        (cx + MILL_BLADE_LEN, cz + MILL_BLADE_LEN),
        (cx + MILL_BLADE_LEN, cz - MILL_BLADE_LEN),
        (cx - MILL_BLADE_LEN, cz + MILL_BLADE_LEN),
        (cx - MILL_BLADE_LEN, cz - MILL_BLADE_LEN),
    ]
}

fn mill_crop_keepout(scenes: &[Scene], cx: i32, cz: i32) -> bool {
    scenes.iter().any(|scene| {
        matches!(
            scene.kind,
            SceneKind::Quarry
                | SceneKind::SiegeCamp
                | SceneKind::Manor
                | SceneKind::HuntingLodge
                | SceneKind::Shipyard
                | SceneKind::Festival
                | SceneKind::PillagerStronghold
                | SceneKind::RuinedCastle
                | SceneKind::Harbour
                | SceneKind::CathedralCity
                | SceneKind::MountainFortress
                | SceneKind::Mine
                | SceneKind::BanditWarCamp
                | SceneKind::BanditHideout
                | SceneKind::TollBridge
                | SceneKind::Riverside
                | SceneKind::MillHamlet
        ) && mill_disc_hits_rect(
            cx,
            cz,
            scene.rect.inflate(match scene.kind {
                SceneKind::PillagerStronghold
                | SceneKind::RuinedCastle
                | SceneKind::Quarry
                | SceneKind::TollBridge
                | SceneKind::Riverside
                | SceneKind::MillHamlet => WAR_SCENE_CROP + MILL_SAIL_RADIUS,
                _ => WAR_SCENE_CROP,
            }),
        )
    })
}

fn windmill_hits(lots: &[Lot], rect: Rect) -> bool {
    lots.iter().any(|lot| {
        if lot.kind != BuildingKind::Windmill {
            return false;
        }
        let (cx, cz) = lot.rect.center();
        mill_disc_hits_rect(cx, cz, rect)
    })
}

fn mill_sail_covers(dx: i32, dz: i32) -> bool {
    let ax = dx.abs();
    let az = dz.abs();
    ax * ax + az * az <= MILL_SAIL_RADIUS * MILL_SAIL_RADIUS
        || (ax == az && ax <= MILL_BLADE_LEN)
        || ((ax - az).abs() == 1 && ax.max(az) <= MILL_BLADE_LEN)
}

fn mill_disc_hits_rect(cx: i32, cz: i32, rect: Rect) -> bool {
    for dz in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
        for dx in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
            if mill_sail_covers(dx, dz) && rect.contains(cx + dx, cz + dz) {
                return true;
            }
        }
    }
    mill_blade_tips(cx, cz)
        .iter()
        .any(|&(tx, tz)| rect.contains(tx, tz))
}

fn mill_keepout(kind: CellKind, lot: u16, skip: Option<u16>) -> bool {
    if skip.is_some_and(|id| lot == id) {
        return false;
    }
    matches!(
        kind,
        CellKind::Building
            | CellKind::Eave
            | CellKind::TownWall
            | CellKind::TownTower
            | CellKind::TownGate
            | CellKind::Well
            | CellKind::Market
            | CellKind::WindSail
            | CellKind::Ship
            | CellKind::Boat
            | CellKind::Dock
            | CellKind::Harbor
            | CellKind::Quay
            | CellKind::Crane
            | CellKind::MineHead
            | CellKind::MineRail
            | CellKind::MineSpoil
            | CellKind::MineAdit
            | CellKind::Burnt
            | CellKind::Breakwater
            | CellKind::SiegeTrench
            | CellKind::CityDitch
            | CellKind::WaterWheel
            | CellKind::MillRace
            | CellKind::Sluice
            | CellKind::Retaining
            | CellKind::Vine
            | CellKind::Lighthouse
            | CellKind::Shrine
            | CellKind::TourneyList
            | CellKind::TourneyStand
            | CellKind::Beacon
            | CellKind::CathedralNave
            | CellKind::CathedralTransept
            | CellKind::CathedralChoir
            | CellKind::CathedralTower
            | CellKind::CathedralButtress
            | CellKind::CastleWall
            | CellKind::CastleKeep
            | CellKind::CastleTower
            | CellKind::CastleGate
            | CellKind::CastleInnerWall
            | CellKind::Palisade
            | CellKind::PalisadeWalk
            | CellKind::Ruin
            | CellKind::Tent
            | CellKind::WarTent
            | CellKind::CampCourt
            | CellKind::FortressWall
            | CellKind::FortressKeep
            | CellKind::FortressTower
            | CellKind::FortressCourt
            | CellKind::FortressGate
            | CellKind::FortressHall
            | CellKind::FortressChapel
            | CellKind::FortressKitchen
            | CellKind::FortressBarracks
            | CellKind::FortressArmoury
            | CellKind::FortressBarbican
            | CellKind::WatchPost
            | CellKind::Cage
            | CellKind::Ford
            | CellKind::Weir
            | CellKind::CutStone
            | CellKind::Maypole
            | CellKind::MarketCross
            | CellKind::Pillory
            | CellKind::Ropewalk
            | CellKind::Slipway
            | CellKind::Sawpit
    )
}

fn reserve_sail_disc(occ: &mut Occupancy, cx: i32, cz: i32, mill: Rect) {
    for dz in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
        for dx in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
            if !mill_sail_covers(dx, dz) {
                continue;
            }
            let x = cx + dx;
            let z = cz + dz;
            if mill.contains(x, z) {
                continue;
            }
            if matches!(occ.kind(x, z), CellKind::Eave | CellKind::Building) {
                continue;
            }
            if matches!(
                occ.kind(x, z),
                CellKind::Empty
                    | CellKind::Farm
                    | CellKind::FarmEdge
                    | CellKind::Green
                    | CellKind::Orchard
                    | CellKind::Pasture
                    | CellKind::Hedge
                    | CellKind::Plaza
                    | CellKind::FieldWall
                    | CellKind::HerbGarden
                    | CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
            ) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
}

pub(crate) fn rect_hits_mill_sail(lots: &[Lot], rect: Rect) -> bool {
    lots.iter().any(|lot| {
        if lot.kind != BuildingKind::Windmill {
            return false;
        }
        let (cx, cz) = lot.rect.center();
        mill_disc_hits_rect(cx, cz, rect)
    })
}

pub(crate) fn paint_wind_sails(occ: &mut Occupancy, lots: &[Lot]) {
    for lot in lots {
        if lot.kind != BuildingKind::Windmill {
            continue;
        }
        let (cx, cz) = lot.rect.center();
        reserve_sail_disc(occ, cx, cz, lot.rect);
        for (sx, sz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            occupy_sail_tip(
                occ,
                lots,
                lot,
                cx + sx * MILL_BLADE_LEN,
                cz + sz * MILL_BLADE_LEN,
            );
            for dist in 1..=MILL_BLADE_LEN {
                let x = cx + sx * dist;
                let z = cz + sz * dist;
                let stitch_z = cz + sz * (dist - 1);
                if !lot.rect.contains(x, z) && crate::stamp::mill_owns_sail(lots, lot, x, z) {
                    occupy_sail_owned(occ, lots, lot, x, z);
                }
                if !lot.rect.contains(x, stitch_z)
                    && crate::stamp::mill_owns_sail(lots, lot, x, stitch_z)
                {
                    occupy_sail_owned(occ, lots, lot, x, stitch_z);
                }
            }
        }
    }
}

fn occupy_sail(occ: &mut Occupancy, x: i32, z: i32) -> bool {
    if occ.kind(x, z) == CellKind::WindSail {
        return true;
    }
    if mill_keepout(occ.kind(x, z), occ.lot(x, z), None) {
        return false;
    }
    occ.set(x, z, CellKind::WindSail, true);
    true
}

fn occupy_sail_owned(occ: &mut Occupancy, lots: &[Lot], mill: &Lot, x: i32, z: i32) -> bool {
    if lots
        .iter()
        .any(|lot| lot.id != mill.id && lot.rect.inflate(1).contains(x, z))
    {
        return false;
    }
    occupy_sail(occ, x, z)
}

fn occupy_sail_tip(occ: &mut Occupancy, lots: &[Lot], mill: &Lot, x: i32, z: i32) {
    let _ = occupy_sail_owned(occ, lots, mill, x, z);
}

fn place_hero(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: Rect,
    town: Rect,
    search: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    capital: bool,
    palette: PaletteKind,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let keep = castle.inflate(10);
    place_cathedral_city(occ, grid, town, keep, search, lots, seed, palette, scenes);
    place_cathedral_district(
        occ, grid, town, keep, search, lots, seed, capital, palette, rng, scenes,
    );
}

fn place_cathedral_district(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    keep_out: Rect,
    search: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    capital: bool,
    palette: PaletteKind,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let yard = if capital {
        find_cathedral_in_town(occ, grid, town, keep_out)
            .or_else(|| find_cathedral_in_town(occ, grid, town_inside_walls(occ, town), keep_out))
            .or_else(|| find_cathedral_site(occ, grid, search, town, keep_out, rng))
    } else if scenes
        .iter()
        .any(|scene| scene.kind == SceneKind::CathedralCity)
    {
        return;
    } else {
        find_cathedral_site(occ, grid, search, town, keep_out, rng)
    };
    let Some(yard) = yard else {
        return;
    };
    evict_lots_from(occ, lots, yard.inflate(2));
    match palette {
        PaletteKind::Sandstone => paint_sandstone_basilica(occ, yard),
        PaletteKind::Spruce => paint_romanesque_church(occ, yard),
        PaletteKind::Oak | PaletteKind::Mangrove => paint_gothic_cathedral(occ, yard, seed),
    }
    scenes.push(Scene {
        kind: SceneKind::Cathedral,
        rect: yard,
    });
    paint_close_in_precinct(occ, grid, lots, seed, yard);
    paint_cathedral_close(occ, grid, lots, seed, yard, keep_out, scenes);
}

fn place_cathedral_city(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    town: Rect,
    keep_out: Rect,
    search: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    palette: PaletteKind,
    scenes: &mut Vec<Scene>,
) {
    if scenes
        .iter()
        .any(|scene| scene.kind == SceneKind::CathedralCity)
    {
        return;
    }
    let mut rng = TownRng::salted(seed, 0xC47E, 38);
    let Some(yard) = find_cathedral_city_site(occ, grid, search, town, keep_out, scenes, &mut rng)
    else {
        return;
    };
    evict_lots_from(occ, lots, yard.inflate(2));
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if cathedral_city_reclaim(occ.kind(x, z)) {
                occ.set(x, z, CellKind::Green, true);
            }
        }
    }
    paint_cathedral_city_walls(occ, yard, facing_town(yard, town));
    let inner = yard.deflate(1);
    let cat_yard = cathedral_city_nave_yard(inner);
    match palette {
        PaletteKind::Sandstone => paint_sandstone_basilica(occ, cat_yard),
        PaletteKind::Spruce => paint_romanesque_church(occ, cat_yard),
        PaletteKind::Oak | PaletteKind::Mangrove => paint_gothic_cathedral(occ, cat_yard, seed),
    }
    paint_cathedral_city_market(occ, inner, cat_yard);
    paint_cathedral_city_lots(
        occ,
        grid,
        lots,
        seed,
        inner,
        cat_yard,
        facing_town(yard, town),
        palette,
    );
    paint_cathedral_city_streets(
        occ,
        inner,
        cat_yard,
        cathedral_city_market_rect(inner, cat_yard),
        facing_town(yard, town),
    );
    scenes.push(Scene {
        kind: SceneKind::CathedralCity,
        rect: yard,
    });
}

fn cathedral_city_reclaim(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Empty
            | CellKind::Green
            | CellKind::Farm
            | CellKind::FarmEdge
            | CellKind::Hedge
            | CellKind::Orchard
            | CellKind::Pasture
            | CellKind::FieldWall
            | CellKind::Plaza
            | CellKind::Eave
            | CellKind::Road
            | CellKind::RoadStairN
            | CellKind::RoadStairS
            | CellKind::RoadStairE
            | CellKind::RoadStairW
    )
}

fn find_cathedral_city_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    for min_relief in [8, 4, 0] {
        let mut best = None;
        let mut best_score = i32::MIN;
        for &(w, d) in &[(80, 64), (72, 60), (64, 52), (56, 48)] {
            let mut z = search.min_z + 8;
            while z + d < search.max_z {
                let mut x = search.min_x + 8;
                while x + w < search.max_x {
                    let rect = Rect::new(x, z, x + w - 1, z + d - 1);
                    x += 10;
                    if town.inflate(20).intersects(rect) || keep_out.intersects(rect) {
                        continue;
                    }
                    if landmark_blocked(scenes, rect.inflate(MIN_SETTLEMENT_GAP)) {
                        continue;
                    }
                    if near_settlement(occ, rect, MIN_SETTLEMENT_GAP) {
                        continue;
                    }
                    if near_river_corridor(grid, rect) {
                        continue;
                    }
                    if near_gothic(occ, rect) {
                        continue;
                    }
                    let dry = grid.dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                    if dry < 78 {
                        continue;
                    }
                    let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                    let relief = hi - lo;
                    if relief < min_relief || relief > 22 || lo <= grid.sea_level + 1 {
                        continue;
                    }
                    if !cathedral_city_site_open(occ, rect) {
                        continue;
                    }
                    let (cx, cz) = rect.center();
                    let (tx, tz) = town.center();
                    let from_town = (cx - tx).abs() + (cz - tz).abs();
                    // Hillside first: 1–2 block contour terraces need relief.
                    // Distance is a tie-break so a far pancake cannot beat a
                    // nearer slope (that was the mean-floor plate).
                    let slope = if (8..=16).contains(&relief) {
                        40 + relief
                    } else if relief >= 4 {
                        10 + relief
                    } else {
                        relief - 24
                    };
                    let score = dry + slope * 8 + from_town / 8 + rng.gen_range(0, 6);
                    if score > best_score {
                        best_score = score;
                        best = Some(rect);
                    }
                }
                z += 10;
            }
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

fn cathedral_city_site_open(occ: &Occupancy, rect: Rect) -> bool {
    let mut n = 0;
    let mut blocked = 0;
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            n += 1;
            if !cathedral_city_reclaim(occ.kind(x, z)) {
                blocked += 1;
            }
        }
    }
    n > 0 && blocked * 5 < n
}

fn paint_cathedral_city_walls(occ: &mut Occupancy, yard: Rect, gate_dir: Dir) {
    let (gx, gz) = yard.center();
    for z in yard.min_z..=yard.max_z {
        for x in yard.min_x..=yard.max_x {
            if !yard.on_edge(x, z) {
                continue;
            }
            let gate = match gate_dir {
                Dir::South => z == yard.max_z && (x - gx).abs() <= 1,
                Dir::North => z == yard.min_z && (x - gx).abs() <= 1,
                Dir::East => x == yard.max_x && (z - gz).abs() <= 1,
                Dir::West => x == yard.min_x && (z - gz).abs() <= 1,
            };
            if gate {
                occ.set(x, z, CellKind::TownGate, true);
                continue;
            }
            occ.set(
                x,
                z,
                if yard.is_corner(x, z) {
                    CellKind::TownTower
                } else {
                    CellKind::TownWall
                },
                true,
            );
        }
    }
}

fn paint_cathedral_city_streets(
    occ: &mut Occupancy,
    inner: Rect,
    cat: Rect,
    market: Option<Rect>,
    gate_dir: Dir,
) {
    let (cx, cz) = inner.center();
    let spine = match gate_dir {
        Dir::North | Dir::South => Rect::new(cx - 1, inner.min_z, cx + 1, inner.max_z),
        Dir::East | Dir::West => Rect::new(inner.min_x, cz - 1, inner.max_x, cz + 1),
    };
    let cross = match gate_dir {
        Dir::North | Dir::South => {
            let z = inner.min_z + inner.depth() / 3;
            Rect::new(inner.min_x, z - 1, inner.max_x, z + 1)
        }
        Dir::East | Dir::West => {
            let x = inner.min_x + inner.width() / 3;
            Rect::new(x - 1, inner.min_z, x + 1, inner.max_z)
        }
    };
    for rect in [spine, cross] {
        paint_cathedral_city_street_strip(occ, inner, cat, None, rect);
    }
    let mut z = inner.min_z + 8;
    while z + 2 < inner.max_z {
        paint_cathedral_city_street_strip(
            occ,
            inner,
            cat,
            market,
            Rect::new(inner.min_x, z - 1, inner.max_x, z + 1),
        );
        z += 10;
    }
    let mut x = inner.min_x + 8;
    while x + 2 < inner.max_x {
        paint_cathedral_city_street_strip(
            occ,
            inner,
            cat,
            market,
            Rect::new(x - 1, inner.min_z, x + 1, inner.max_z),
        );
        x += 10;
    }
}

fn cathedral_city_street_cell(kind: CellKind) -> bool {
    matches!(
        kind,
        CellKind::Green | CellKind::Empty | CellKind::Plaza | CellKind::Eave
    )
}

fn cathedral_city_can_street(
    occ: &Occupancy,
    inner: Rect,
    cat: Rect,
    market: Option<Rect>,
    x: i32,
    z: i32,
) -> bool {
    inner.contains(x, z)
        && !cat.contains(x, z)
        && market.is_none_or(|m| !m.contains(x, z))
        && (cathedral_city_street_cell(occ.kind(x, z))
            || occ.kind(x, z).is_road_surface()
            || matches!(occ.kind(x, z), CellKind::Well | CellKind::Fountain))
}

fn paint_cathedral_city_street_strip(
    occ: &mut Occupancy,
    inner: Rect,
    cat: Rect,
    market: Option<Rect>,
    rect: Rect,
) {
    let along_x = rect.width() >= rect.depth();
    if along_x {
        let z0 = rect.min_z.midpoint(rect.max_z);
        let mut x = rect.min_x;
        while x <= rect.max_x {
            let cells = [(x, z0 - 1), (x, z0), (x, z0 + 1)];
            if cells
                .iter()
                .all(|&(cx, cz)| cathedral_city_can_street(occ, inner, cat, market, cx, cz))
            {
                for (cx, cz) in cells {
                    if cathedral_city_street_cell(occ.kind(cx, cz)) {
                        occ.set(cx, cz, CellKind::Road, true);
                    }
                }
            }
            x += 1;
        }
    } else {
        let x0 = rect.min_x.midpoint(rect.max_x);
        let mut z = rect.min_z;
        while z <= rect.max_z {
            let cells = [(x0 - 1, z), (x0, z), (x0 + 1, z)];
            if cells
                .iter()
                .all(|&(cx, cz)| cathedral_city_can_street(occ, inner, cat, market, cx, cz))
            {
                for (cx, cz) in cells {
                    if cathedral_city_street_cell(occ.kind(cx, cz)) {
                        occ.set(cx, cz, CellKind::Road, true);
                    }
                }
            }
            z += 1;
        }
    }
}

fn cathedral_city_nave_yard(inner: Rect) -> Rect {
    // South strip holds the market and guild halls so they do not clip the apse.
    let south_reserve = 18;
    let w = 42.min(inner.width() - 8);
    let d = 28.min(inner.depth() - south_reserve - 2);
    let x0 = inner.min_x + (inner.width() - w) / 2;
    let z0 = inner.min_z + 2;
    Rect::new(x0, z0, x0 + w - 1, z0 + d - 1)
}

fn cathedral_city_market_rect(inner: Rect, cat: Rect) -> Option<Rect> {
    let w = 14.min(inner.width() - 8);
    let d = 12.min((inner.max_z - cat.max_z - 3).max(0));
    if w < 8 || d < 8 {
        return None;
    }
    let mx0 = inner.min_x + (inner.width() - w) / 2;
    let mz0 = cat.max_z + 3;
    let market = Rect::new(mx0, mz0, mx0 + w - 1, mz0 + d - 1);
    (inner.contains(market.min_x, market.min_z)
        && inner.contains(market.max_x, market.max_z)
        && !market.intersects(cat))
    .then_some(market)
}

fn paint_cathedral_city_market(occ: &mut Occupancy, inner: Rect, cat: Rect) {
    let Some(market) = cathedral_city_market_rect(inner, cat) else {
        return;
    };
    occ.fill(market, CellKind::Plaza, true);
    // Keep the well off the 3-wide spine so streets stay walkable width.
    occ.set(market.min_x + 2, market.min_z + 2, CellKind::Well, true);
    occ.set(market.min_x + 3, market.min_z + 2, CellKind::Fountain, true);
}

fn paint_cathedral_city_lots(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    inner: Rect,
    cat: Rect,
    gate_dir: Dir,
    palette: PaletteKind,
) {
    let (hw, hd) = BuildingKind::TownHall.size();
    let market = cathedral_city_market_rect(inner, cat);
    let guild_z1 = market.map_or(inner.max_z - 3, |m| m.max_z.min(inner.max_z - 3));
    let guilds = [
        Rect::new(
            inner.min_x + 3,
            guild_z1 - hd + 1,
            inner.min_x + 2 + hw,
            guild_z1,
        ),
        Rect::new(
            inner.max_x - 2 - hw,
            guild_z1 - hd + 1,
            inner.max_x - 3,
            guild_z1,
        ),
    ];
    for guild in guilds {
        if !inner.contains(guild.min_x, guild.min_z) || !inner.contains(guild.max_x, guild.max_z) {
            continue;
        }
        if guild.intersects(cat) || market.is_some_and(|m| guild.intersects(m)) {
            continue;
        }
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::TownHall,
            guild,
            Dir::North,
        );
    }
    let (sw, sd) = BuildingKind::Stall.size();
    if let Some(market) = market {
        let (mx, mz) = market.center();
        for stall in [
            Rect::new(mx - sw - 2, mz - sd / 2, mx - 3, mz - sd / 2 + sd - 1),
            Rect::new(mx + 3, mz - sd / 2, mx + 2 + sw, mz - sd / 2 + sd - 1),
        ] {
            if inner.contains(stall.min_x, stall.min_z)
                && inner.contains(stall.max_x, stall.max_z)
                && !stall.intersects(cat)
                && market.contains(stall.min_x, stall.min_z)
            {
                let _ = force_lot(
                    occ,
                    grid,
                    lots,
                    seed,
                    BuildingKind::Stall,
                    stall,
                    Dir::South,
                );
            }
        }
    }
    let house_kinds: &[BuildingKind] = match palette {
        PaletteKind::Sandstone => &[
            BuildingKind::Townhouse,
            BuildingKind::Cottage,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
            BuildingKind::Townhouse,
        ],
        PaletteKind::Spruce => &[
            BuildingKind::Longhouse,
            BuildingKind::Timber,
            BuildingKind::Cottage,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
        ],
        PaletteKind::Oak => &[
            BuildingKind::Townhouse,
            BuildingKind::Timber,
            BuildingKind::Cottage,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
        ],
        PaletteKind::Mangrove => &[
            BuildingKind::StiltHouse,
            BuildingKind::FishMarket,
            BuildingKind::Cottage,
            BuildingKind::Tavern,
            BuildingKind::Blacksmith,
        ],
    };
    let mut z = inner.min_z + 2;
    let mut i = 0u16;
    while z + 9 < inner.max_z - 2 {
        let mut x = inner.min_x + 2;
        while x + 10 < inner.max_x - 2 {
            let kind = house_kinds[(i as usize) % house_kinds.len()];
            let (w, d) = kind.size();
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += w + 2;
            i = i.wrapping_add(1);
            if !inner.contains(rect.min_x, rect.min_z) || !inner.contains(rect.max_x, rect.max_z) {
                continue;
            }
            if rect.intersects(cat.inflate(1)) || market.is_some_and(|m| rect.intersects(m)) {
                continue;
            }
            let (cx, cz) = inner.center();
            let on_spine = match gate_dir {
                Dir::North | Dir::South => (rect.min_x..=rect.max_x).any(|rx| (rx - cx).abs() <= 1),
                Dir::East | Dir::West => (rect.min_z..=rect.max_z).any(|rz| (rz - cz).abs() <= 1),
            };
            if on_spine {
                continue;
            }
            let on_cross = match gate_dir {
                Dir::North | Dir::South => {
                    let zc = inner.min_z + inner.depth() / 3;
                    (rect.min_z..=rect.max_z).any(|rz| (rz - zc).abs() <= 1)
                }
                Dir::East | Dir::West => {
                    let xc = inner.min_x + inner.width() / 3;
                    (rect.min_x..=rect.max_x).any(|rx| (rx - xc).abs() <= 1)
                }
            };
            if on_cross {
                continue;
            }
            let facing = if (z - inner.min_z) < (inner.max_z - z) {
                gate_dir.opposite()
            } else {
                gate_dir
            };
            let _ = force_lot(occ, grid, lots, seed, kind, rect, facing);
        }
        z += 10;
    }
}

fn lot_is_crossing_gatehouse(occ: &Occupancy, lot: &Lot) -> bool {
    if !matches!(lot.kind, BuildingKind::Watchtower | BuildingKind::Cottage) {
        return false;
    }
    for z in lot.rect.min_z - 2..=lot.rect.max_z + 2 {
        for x in lot.rect.min_x - 2..=lot.rect.max_x + 2 {
            if matches!(occ.kind(x, z), CellKind::Bridge | CellKind::PalisadeGate) {
                return true;
            }
        }
    }
    false
}

pub(crate) fn evict_lots_from(occ: &mut Occupancy, lots: &mut Vec<Lot>, rect: Rect) {
    let ids: Vec<u16> = lots
        .iter()
        .filter(|lot| lot.rect.intersects(rect))
        .filter(|lot| !lot_is_crossing_gatehouse(occ, lot))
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
                let kind = occ.kind(x, z);
                if kind.is_castle()
                    || matches!(
                        kind,
                        CellKind::TownWall
                            | CellKind::TownTower
                            | CellKind::TownGate
                            | CellKind::Market
                            | CellKind::Well
                            | CellKind::Fountain
                            | CellKind::Road
                            | CellKind::RoadStairN
                            | CellKind::RoadStairS
                            | CellKind::RoadStairE
                            | CellKind::RoadStairW
                            | CellKind::Bridge
                            | CellKind::CityDitch
                    )
                {
                    continue;
                }
                occ.set(x, z, CellKind::Empty, true);
            }
        }
    }
}

/// Bounding box of the civic curtain. On a waterfront capital `grow_lower_city`
/// can clip the outer ring to a sliver; the inner town wall still marks the city.
fn town_inside_walls(occ: &Occupancy, town: Rect) -> Rect {
    let mut min_x = i32::MAX;
    let mut min_z = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_z = i32::MIN;
    let mut n = 0;
    for z in occ.bounds.min_z..=occ.bounds.max_z {
        for x in occ.bounds.min_x..=occ.bounds.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
            ) {
                n += 1;
                min_x = min_x.min(x);
                min_z = min_z.min(z);
                max_x = max_x.max(x);
                max_z = max_z.max(z);
            }
        }
    }
    if n < 16 {
        return town;
    }
    Rect::new(min_x, min_z, max_x, max_z)
}

fn find_cathedral_in_town(
    occ: &Occupancy,
    grid: &HeightGrid,
    town: Rect,
    keep_out: Rect,
) -> Option<Rect> {
    let inner = town.deflate(3);
    for &(w, d) in &[
        (64, 48),
        (56, 42),
        (48, 36),
        (42, 34),
        (38, 30),
        (34, 26),
        (30, 24),
    ] {
        if inner.width() < w || inner.depth() < d {
            continue;
        }
        let mut best = None;
        let mut best_s = i32::MIN;
        let mut z = inner.min_z;
        while z + d <= inner.max_z {
            let mut x = inner.min_x;
            while x + w <= inner.max_x {
                let rect = Rect::new(x, z, x + w - 1, z + d - 1);
                x += 8;
                // keep_out is castle.inflate(10); the lower city sits against
                // that margin, so only skip the keep itself.
                if keep_out.deflate(8).intersects(rect) {
                    continue;
                }
                let dry = grid.dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                if dry < 70 {
                    continue;
                }
                let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                if hi - lo > 36 {
                    continue;
                }
                let mut n = 0;
                let mut blocked = 0;
                let mut civic = 0;
                for zz in rect.min_z..=rect.max_z {
                    for xx in rect.min_x..=rect.max_x {
                        n += 1;
                        let kind = occ.kind(xx, zz);
                        if kind.is_castle()
                            || matches!(
                                kind,
                                CellKind::TownWall
                                    | CellKind::TownTower
                                    | CellKind::TownGate
                                    | CellKind::CathedralNave
                                    | CellKind::CathedralTransept
                                    | CellKind::CathedralChoir
                                    | CellKind::CathedralTower
                                    | CellKind::CityDitch
                            )
                        {
                            blocked += 1;
                        }
                        if matches!(kind, CellKind::Market | CellKind::Well | CellKind::Fountain) {
                            civic += 1;
                        }
                    }
                }
                if n == 0 || blocked * 2 > n {
                    continue;
                }
                let (cx, cz) = rect.center();
                let (kx, kz) = keep_out.center();
                let (tx, tz) = town.center();
                let from_keep = (cx - kx).abs() + (cz - kz).abs();
                let from_center = (cx - tx).abs() + (cz - tz).abs();
                let score = from_keep * 2 - from_center * 3 + (n - blocked) - (hi - lo) * 2 + dry
                    - civic * 4;
                if score > best_s {
                    best_s = score;
                    best = Some(rect);
                }
            }
            z += 8;
        }
        if best.is_some() {
            return best;
        }
    }
    // Cramped waterfront capitals: take the driest 24×20 off the keep walls.
    let keep = keep_out.deflate(8);
    for &(w, d) in &[(30, 24), (24, 20)] {
        if inner.width() < w || inner.depth() < d {
            continue;
        }
        let mut best = None;
        let mut best_s = i32::MIN;
        let mut z = inner.min_z;
        while z + d <= inner.max_z {
            let mut x = inner.min_x;
            while x + w <= inner.max_x {
                let rect = Rect::new(x, z, x + w - 1, z + d - 1);
                x += 4;
                if keep.intersects(rect) {
                    continue;
                }
                let dry = grid.dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                if dry < 40 {
                    continue;
                }
                let (cx, cz) = rect.center();
                if !grid.is_dry(cx, cz) {
                    continue;
                }
                if dry > best_s {
                    best_s = dry;
                    best = Some(rect);
                }
            }
            z += 4;
        }
        if best.is_some() {
            return best;
        }
    }
    None
}

fn paint_close_in_precinct(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    yard: Rect,
) {
    if let Some(grave) = find_precinct_pad(occ, yard, 12, 10) {
        paint_graveyard(occ, grave);
    }
    if let Some(cloister) = find_precinct_pad(occ, yard, 12, 12) {
        occ.fill(cloister, CellKind::Arcade, false);
        occ.fill(cloister.deflate(2), CellKind::Green, false);
    }
    if let Some(bishop) = find_precinct_pad(occ, yard, 9, 8) {
        let _ = force_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Townhouse,
            bishop,
            Dir::East,
        );
    }
}

fn find_precinct_pad(occ: &Occupancy, yard: Rect, w: i32, d: i32) -> Option<Rect> {
    let mut z = yard.min_z;
    while z + d <= yard.max_z {
        let mut x = yard.min_x;
        while x + w <= yard.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 4;
            if precinct_open(occ, rect) {
                return Some(rect);
            }
        }
        z += 4;
    }
    None
}

fn precinct_open(occ: &Occupancy, rect: Rect) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    let mut n = 0;
    let mut open = 0;
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            n += 1;
            let kind = occ.kind(x, z);
            if matches!(
                kind,
                CellKind::CathedralNave
                    | CellKind::CathedralTransept
                    | CellKind::CathedralChoir
                    | CellKind::CathedralTower
                    | CellKind::CathedralButtress
                    | CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Building
            ) {
                return false;
            }
            if matches!(
                kind,
                CellKind::Empty
                    | CellKind::Green
                    | CellKind::Hedge
                    | CellKind::Plaza
                    | CellKind::Eave
            ) {
                open += 1;
            }
        }
    }
    n > 0 && open * 2 >= n
}

fn paint_cathedral_close(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    yard: Rect,
    keep_out: Rect,
    scenes: &mut Vec<Scene>,
) {
    let grave = [
        Rect::new(
            yard.max_x + 1,
            yard.min_z + 2,
            yard.max_x + 16,
            yard.min_z + 15,
        ),
        Rect::new(
            yard.min_x + 2,
            yard.max_z + 1,
            yard.min_x + 17,
            yard.max_z + 14,
        ),
        Rect::new(
            yard.min_x - 16,
            yard.min_z + 2,
            yard.min_x - 1,
            yard.min_z + 15,
        ),
    ];
    let cloister = [
        Rect::new(
            yard.min_x + 4,
            yard.max_z + 1,
            yard.min_x + 17,
            yard.max_z + 14,
        ),
        Rect::new(
            yard.min_x + 4,
            yard.min_z - 14,
            yard.min_x + 17,
            yard.min_z - 1,
        ),
        Rect::new(
            yard.max_x + 1,
            yard.min_z + 8,
            yard.max_x + 14,
            yard.min_z + 21,
        ),
    ];
    let bishop = [
        Rect::new(
            yard.min_x - 11,
            yard.min_z + 4,
            yard.min_x - 2,
            yard.min_z + 12,
        ),
        Rect::new(
            yard.min_x + 2,
            yard.min_z - 10,
            yard.min_x + 11,
            yard.min_z - 2,
        ),
        Rect::new(
            yard.max_x + 2,
            yard.max_z - 12,
            yard.max_x + 11,
            yard.max_z - 3,
        ),
    ];
    let mut close = yard;
    let mut painted = false;
    let mut used: Vec<Rect> = Vec::new();
    for rect in grave {
        if used.iter().any(|u| u.intersects(rect)) {
            continue;
        }
        if !close_site_ok(occ, grid, rect, keep_out) {
            continue;
        }
        paint_graveyard(occ, rect);
        used.push(rect);
        close = union_scene(close, rect);
        painted = true;
        break;
    }
    for rect in cloister {
        if used.iter().any(|u| u.intersects(rect)) {
            continue;
        }
        if !close_site_ok(occ, grid, rect, keep_out) {
            continue;
        }
        occ.fill(rect, CellKind::Arcade, false);
        occ.fill(rect.deflate(2), CellKind::Green, false);
        used.push(rect);
        close = union_scene(close, rect);
        painted = true;
        break;
    }
    for rect in bishop {
        if used.iter().any(|u| u.intersects(rect)) {
            continue;
        }
        if !close_site_ok(occ, grid, rect, keep_out) {
            continue;
        }
        if try_lot(
            occ,
            grid,
            lots,
            seed,
            BuildingKind::Townhouse,
            rect,
            Dir::East,
        )
        .is_none()
        {
            let _ = force_lot(
                occ,
                grid,
                lots,
                seed,
                BuildingKind::Townhouse,
                rect,
                Dir::East,
            );
        }
        used.push(rect);
        close = union_scene(close, rect);
        painted = true;
        break;
    }
    if painted {
        scenes.push(Scene {
            kind: SceneKind::CathedralClose,
            rect: close,
        });
    }
}

fn union_scene(a: Rect, b: Rect) -> Rect {
    Rect::new(
        a.min_x.min(b.min_x),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_z.max(b.max_z),
    )
}

fn close_site_ok(occ: &Occupancy, grid: &HeightGrid, rect: Rect, keep_out: Rect) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    if keep_out.intersects(rect) {
        return false;
    }
    if !grid.rect_is_dry(rect) {
        return false;
    }
    let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
    if hi - lo > 16 || lo <= grid.sea_level + 1 {
        return false;
    }
    let mut n = 0;
    let mut blocked = 0;
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            n += 1;
            let kind = occ.kind(x, z);
            if kind == CellKind::Building {
                return false;
            }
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
                        | CellKind::CathedralNave
                        | CellKind::CathedralTransept
                        | CellKind::CathedralChoir
                        | CellKind::CathedralTower
                        | CellKind::CathedralButtress
                        | CellKind::Ship
                        | CellKind::Harbor
                        | CellKind::Quay
                )
            {
                blocked += 1;
            }
        }
    }
    n > 0 && blocked * 4 < n
}

/// Plains/harbour gothic: twin west, one west, crossing, extra lanterns.
fn gothic_tower_plan(seed: u64) -> (bool, bool, bool, bool) {
    // 20261025 % 5 == 0 keeps the twin-west + crossing plan the tests pin.
    match seed % 5 {
        0 => (true, true, true, false),
        1 => (true, true, false, true),
        2 => (true, false, true, false),
        3 => (false, true, true, true),
        _ => (true, true, true, true),
    }
}

fn paint_gothic_cathedral(occ: &mut Occupancy, yard: Rect, seed: u64) {
    occ.fill(yard, CellKind::Plaza, true);
    let (_, cz) = yard.center();
    let nave_h = if yard.depth() >= 26 { 6 } else { 5 };
    let nave = Rect::new(yard.min_x + 6, cz - nave_h, yard.max_x - 10, cz + nave_h);
    let west = Rect::new(
        yard.min_x + 1,
        nave.min_z - 1,
        nave.min_x - 1,
        nave.max_z + 1,
    );
    occ.fill(west, CellKind::Plaza, true);
    occ.set(west.center().0, west.center().1, CellKind::Fountain, true);
    let south = Rect::new(
        nave.min_x + 4,
        yard.max_z - 4,
        yard.max_x - 3,
        yard.max_z - 1,
    );
    occ.fill(south, CellKind::Plaza, true);
    for x in west.min_x..=nave.min_x {
        occ.set(x, cz, CellKind::Plaza, true);
    }

    occ.fill(nave, CellKind::CathedralNave, true);
    let tx = nave.min_x.midpoint(nave.max_x);
    let transept = Rect::new(tx - 4, yard.min_z + 3, tx + 4, yard.max_z - 4);
    occ.fill(transept, CellKind::CathedralTransept, true);

    let choir = Rect::new(nave.max_x + 1, nave.min_z, nave.max_x + 5, nave.max_z);
    occ.fill(choir, CellKind::CathedralChoir, true);
    let apse_x0 = choir.max_x + 1;
    for x in apse_x0..=yard.max_x - 2 {
        let half = (4 - (x - apse_x0)).max(1);
        for z in cz - half..=cz + half {
            occ.set(x, z, CellKind::CathedralChoir, true);
        }
    }

    let (north_west, south_west, crossing, lanterns) = gothic_tower_plan(seed);
    if north_west {
        occ.fill(
            Rect::new(nave.min_x, nave.min_z - 6, nave.min_x + 5, nave.min_z - 1),
            CellKind::CathedralTower,
            true,
        );
    }
    if south_west {
        occ.fill(
            Rect::new(nave.min_x, nave.max_z + 1, nave.min_x + 5, nave.max_z + 6),
            CellKind::CathedralTower,
            true,
        );
    }
    if crossing {
        occ.fill(
            Rect::new(tx - 3, cz - 3, tx + 2, cz + 2),
            CellKind::CathedralTower,
            true,
        );
    }
    if lanterns {
        occ.fill(
            Rect::new(
                choir.max_x - 1,
                nave.min_z - 5,
                choir.max_x + 3,
                nave.min_z - 1,
            ),
            CellKind::CathedralTower,
            true,
        );
        occ.fill(
            Rect::new(
                choir.max_x - 1,
                nave.max_z + 1,
                choir.max_x + 3,
                nave.max_z + 5,
            ),
            CellKind::CathedralTower,
            true,
        );
    }

    for x in (nave.min_x + 3..=nave.max_x).step_by(3) {
        if x <= nave.min_x + 5 {
            continue;
        }
        if x >= transept.min_x - 1 && x <= transept.max_x + 1 {
            continue;
        }
        occ.set(x, nave.min_z - 1, CellKind::CathedralButtress, true);
        occ.set(x, nave.min_z - 2, CellKind::CathedralButtress, true);
        occ.set(x, nave.min_z - 3, CellKind::CathedralButtress, true);
        occ.set(x, nave.max_z + 1, CellKind::CathedralButtress, true);
        occ.set(x, nave.max_z + 2, CellKind::CathedralButtress, true);
        occ.set(x, nave.max_z + 3, CellKind::CathedralButtress, true);
    }
    for dz in [1, 2, 3] {
        occ.set(
            choir.min_x + 2,
            nave.min_z - dz,
            CellKind::CathedralButtress,
            true,
        );
        occ.set(
            choir.min_x + 2,
            nave.max_z + dz,
            CellKind::CathedralButtress,
            true,
        );
    }
}

/// Desert megacity: sandstone basilica, gold dome, one minaret bell tower.
fn paint_sandstone_basilica(occ: &mut Occupancy, yard: Rect) {
    occ.fill(yard, CellKind::Plaza, true);
    let (_, cz) = yard.center();
    let nave_h = if yard.depth() >= 26 { 7 } else { 6 };
    let nave = Rect::new(yard.min_x + 8, cz - nave_h, yard.max_x - 8, cz + nave_h);
    occ.fill(nave, CellKind::CathedralNave, true);
    let (nx, nz) = nave.center();
    occ.fill(
        Rect::new(nx - 7, nz - 7, nx + 7, nz + 7),
        CellKind::CathedralChoir,
        true,
    );
    let east = Rect::new(
        nave.max_x + 1,
        nz - 4,
        (nave.max_x + 6).min(yard.max_x - 2),
        nz + 4,
    );
    occ.fill(east, CellKind::CathedralTransept, true);
    occ.fill(
        Rect::new(
            nave.min_x - 7,
            nave.max_z - 3,
            nave.min_x + 1,
            nave.max_z + 5,
        ),
        CellKind::CathedralTower,
        true,
    );
    let west = Rect::new(yard.min_x + 1, nave.min_z, nave.min_x - 6, nave.max_z);
    occ.fill(west, CellKind::Plaza, true);
    occ.set(west.center().0, west.center().1, CellKind::Fountain, true);
}

/// Taiga megacity: spruce-and-stone Romanesque, round towers, no flyers.
fn paint_romanesque_church(occ: &mut Occupancy, yard: Rect) {
    occ.fill(yard, CellKind::Plaza, true);
    let (_, cz) = yard.center();
    let nave_h = if yard.depth() >= 26 { 6 } else { 5 };
    let nave = Rect::new(yard.min_x + 7, cz - nave_h, yard.max_x - 8, cz + nave_h);
    occ.fill(nave, CellKind::CathedralNave, true);
    let tx = nave.min_x.midpoint(nave.max_x);
    occ.fill(
        Rect::new(tx - 4, yard.min_z + 4, tx + 4, yard.max_z - 4),
        CellKind::CathedralTransept,
        true,
    );
    occ.fill(
        Rect::new(
            nave.max_x + 1,
            nave.min_z + 1,
            nave.max_x + 5,
            nave.max_z - 1,
        ),
        CellKind::CathedralChoir,
        true,
    );
    let corners = [
        Rect::new(
            nave.min_x - 4,
            nave.min_z - 4,
            nave.min_x + 1,
            nave.min_z + 1,
        ),
        Rect::new(
            nave.min_x - 4,
            nave.max_z - 1,
            nave.min_x + 1,
            nave.max_z + 4,
        ),
        Rect::new(
            nave.max_x - 1,
            nave.min_z - 4,
            nave.max_x + 4,
            nave.min_z + 1,
        ),
        Rect::new(
            nave.max_x - 1,
            nave.max_z - 1,
            nave.max_x + 4,
            nave.max_z + 4,
        ),
    ];
    for tower in corners {
        occ.fill(tower, CellKind::CathedralTower, true);
    }
    occ.fill(
        Rect::new(tx - 2, cz - 2, tx + 2, cz + 2),
        CellKind::CathedralTower,
        true,
    );
    let west = Rect::new(yard.min_x + 1, nave.min_z, nave.min_x - 5, nave.max_z);
    occ.fill(west, CellKind::Plaza, true);
    occ.set(west.center().0, west.center().1, CellKind::Fountain, true);
}

fn place_mine(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    if scenes.iter().any(|scene| scene.kind == SceneKind::Mine) {
        return;
    }
    let Some(yard) = find_peak_site(occ, grid, search, town, keep_out, 22, 16, 10, rng) else {
        return;
    };
    occ.fill(yard.inflate(6), CellKind::Green, false);
    occ.fill(yard, CellKind::Green, true);
    let (cx, cz) = yard.center();
    let uphill = mine_uphill(grid, yard);
    let adit = match uphill {
        Dir::North => Rect::new(cx - 2, yard.min_z, cx + 2, yard.min_z + 3),
        Dir::South => Rect::new(cx - 2, yard.max_z - 3, cx + 2, yard.max_z),
        Dir::West => Rect::new(yard.min_x, cz - 2, yard.min_x + 3, cz + 2),
        Dir::East => Rect::new(yard.max_x - 3, cz - 2, yard.max_x, cz + 2),
    };
    occ.fill(adit, CellKind::MineAdit, true);
    occ.fill(
        Rect::new(cx - 3, cz - 3, cx + 3, cz + 3),
        CellKind::MineHead,
        true,
    );
    match uphill {
        Dir::North | Dir::South => {
            let x0 = cx;
            let z0 = adit.center().1;
            let z1 = if uphill == Dir::North {
                yard.max_z - 2
            } else {
                yard.min_z + 2
            };
            let (lo, hi) = if z0 <= z1 { (z0, z1) } else { (z1, z0) };
            for z in lo..=hi {
                if matches!(
                    occ.kind(x0, z),
                    CellKind::Green | CellKind::MineHead | CellKind::MineAdit
                ) {
                    occ.set(x0, z, CellKind::MineRail, true);
                }
                if matches!(
                    occ.kind(x0 + 1, z),
                    CellKind::Green | CellKind::MineHead | CellKind::MineAdit
                ) {
                    occ.set(x0 + 1, z, CellKind::MineRail, true);
                }
            }
        }
        Dir::East | Dir::West => {
            let z0 = cz;
            let x0 = adit.center().0;
            let x1 = if uphill == Dir::West {
                yard.max_x - 2
            } else {
                yard.min_x + 2
            };
            let (lo, hi) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
            for x in lo..=hi {
                if matches!(
                    occ.kind(x, z0),
                    CellKind::Green | CellKind::MineHead | CellKind::MineAdit
                ) {
                    occ.set(x, z0, CellKind::MineRail, true);
                }
                if matches!(
                    occ.kind(x, z0 + 1),
                    CellKind::Green | CellKind::MineHead | CellKind::MineAdit
                ) {
                    occ.set(x, z0 + 1, CellKind::MineRail, true);
                }
            }
        }
    }
    let spoil = match uphill.opposite() {
        Dir::North => Rect::new(yard.min_x + 1, yard.min_z, yard.max_x - 1, yard.min_z + 3),
        Dir::South => Rect::new(yard.min_x + 1, yard.max_z - 3, yard.max_x - 1, yard.max_z),
        Dir::West => Rect::new(yard.min_x, yard.min_z + 1, yard.min_x + 3, yard.max_z - 1),
        Dir::East => Rect::new(yard.max_x - 3, yard.min_z + 1, yard.max_x, yard.max_z - 1),
    };
    occ.fill(spoil, CellKind::MineSpoil, true);
    scenes.push(Scene {
        kind: SceneKind::Mine,
        rect: yard.inflate(6),
    });
}

fn mine_uphill(grid: &HeightGrid, yard: Rect) -> Dir {
    let (cx, cz) = yard.center();
    let north = grid.mean(yard.min_x, yard.min_z, yard.max_x, yard.min_z + 2);
    let south = grid.mean(yard.min_x, yard.max_z - 2, yard.max_x, yard.max_z);
    let west = grid.mean(yard.min_x, yard.min_z, yard.min_x + 2, yard.max_z);
    let east = grid.mean(yard.max_x - 2, yard.min_z, yard.max_x, yard.max_z);
    let _ = (cx, cz);
    let mut best = Dir::North;
    let mut h = north;
    if south > h {
        best = Dir::South;
        h = south;
    }
    if west > h {
        best = Dir::West;
        h = west;
    }
    if east > h {
        best = Dir::East;
    }
    best
}

fn place_tourney(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: Rect,
    town: Rect,
    search: Rect,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let keep_out = castle.inflate(4);
    let Some(yard) = find_tourney_site(occ, grid, search, town, castle, keep_out, 40, 24, 16, rng)
        .or_else(|| find_tourney_site(occ, grid, search, town, castle, keep_out, 36, 22, 16, rng))
    else {
        return;
    };
    occ.fill(yard.inflate(6), CellKind::Green, false);
    occ.fill(yard, CellKind::Green, true);
    let (cx, cz) = yard.center();
    let (kx, kz) = castle.center();
    let along_x = yard.width() >= yard.depth();
    let north_closer = (yard.min_z - kz).abs() <= (yard.max_z - kz).abs();
    let west_closer = (yard.min_x - kx).abs() <= (yard.max_x - kx).abs();
    // Lists long enough for a 30-block tilt, five wide: fence, sand, tilt, sand, fence.
    let inset = if along_x {
        ((yard.width() - 32) / 2).clamp(4, 10)
    } else {
        ((yard.depth() - 32) / 2).clamp(4, 10)
    };
    if along_x {
        occ.fill(
            Rect::new(yard.min_x + inset, cz - 2, yard.max_x - inset, cz + 2),
            CellKind::TourneyList,
            true,
        );
        let stand = if north_closer {
            Rect::new(
                yard.min_x + inset + 2,
                yard.min_z + 6,
                yard.max_x - inset - 2,
                yard.min_z + 9,
            )
        } else {
            Rect::new(
                yard.min_x + inset + 2,
                yard.max_z - 9,
                yard.max_x - inset - 2,
                yard.max_z - 6,
            )
        };
        occ.fill(stand, CellKind::TourneyStand, true);
    } else {
        occ.fill(
            Rect::new(cx - 2, yard.min_z + inset, cx + 2, yard.max_z - inset),
            CellKind::TourneyList,
            true,
        );
        let stand = if west_closer {
            Rect::new(
                yard.min_x + 6,
                yard.min_z + inset + 2,
                yard.min_x + 9,
                yard.max_z - inset - 2,
            )
        } else {
            Rect::new(
                yard.max_x - 9,
                yard.min_z + inset + 2,
                yard.max_x - 6,
                yard.max_z - inset - 2,
            )
        };
        occ.fill(stand, CellKind::TourneyStand, true);
    }
    let tents = [
        Rect::new(yard.min_x, yard.min_z, yard.min_x + 4, yard.min_z + 4),
        Rect::new(yard.max_x - 4, yard.min_z, yard.max_x, yard.min_z + 4),
        Rect::new(yard.min_x, yard.max_z - 4, yard.min_x + 4, yard.max_z),
        Rect::new(yard.max_x - 4, yard.max_z - 4, yard.max_x, yard.max_z),
    ];
    for pad in tents {
        occ.fill(pad, CellKind::Tent, true);
    }
    let royal = if along_x {
        if north_closer {
            Rect::new(cx - 3, yard.min_z, cx + 3, yard.min_z + 4)
        } else {
            Rect::new(cx - 3, yard.max_z - 4, cx + 3, yard.max_z)
        }
    } else if west_closer {
        Rect::new(yard.min_x, cz - 3, yard.min_x + 4, cz + 3)
    } else {
        Rect::new(yard.max_x - 4, cz - 3, yard.max_x, cz + 3)
    };
    occ.fill(royal, CellKind::TourneyStand, true);
    // Armoury takes the corner pavilion furthest from the royal box.
    if let Some(pad) = tents.iter().copied().find(|pad| !pad.intersects(royal)) {
        occ.fill(pad, CellKind::WarTent, true);
    }
    scenes.push(Scene {
        kind: SceneKind::Tourney,
        rect: yard.inflate(4),
    });
}

fn place_siege_camp(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    castle: Rect,
    town: Rect,
    search: Rect,
    lots: &mut Vec<Lot>,
    seed: u64,
    rng: &mut TownRng,
    scenes: &mut Vec<Scene>,
) {
    let keep_out = castle.inflate(2);
    let Some(yard) = find_siege_camp_site(occ, grid, search, town, castle, keep_out, scenes, rng)
    else {
        return;
    };
    if landmark_blocked(scenes, yard) {
        return;
    }
    let face = gate_face_toward(yard, castle);
    let works = union_scene_rect(yard.inflate(4), siege_treb_apron(yard, face));
    occ.fill(works, CellKind::Green, false);
    occ.fill(yard, CellKind::Green, true);
    paint_staked_palisade(occ, yard);
    paint_palisade_gate(occ, yard, face);
    let walk = yard.deflate(1);
    for z in walk.min_z..=walk.max_z {
        for x in walk.min_x..=walk.max_x {
            if walk.on_edge(x, z) {
                occ.set(x, z, CellKind::PalisadeWalk, true);
            }
        }
    }
    paint_siege_earthworks(occ, yard, castle, town);
    paint_siege_trebuchets(occ, yard, face, castle, town);
    paint_siege_camp_interior(occ, grid, yard, face, lots, seed);
    scenes.push(Scene {
        kind: SceneKind::SiegeCamp,
        rect: works,
    });
}

fn siege_face_gap(yard: Rect, face: Dir, castle: Rect) -> i32 {
    match face {
        Dir::North => yard.min_z - castle.max_z - 1,
        Dir::South => castle.min_z - yard.max_z - 1,
        Dir::West => yard.min_x - castle.max_x - 1,
        Dir::East => castle.min_x - yard.max_x - 1,
    }
}

fn siege_treb_apron(yard: Rect, face: Dir) -> Rect {
    match face {
        Dir::South => Rect::new(yard.min_x, yard.max_z + 1, yard.max_x, yard.max_z + 14),
        Dir::North => Rect::new(yard.min_x, yard.min_z - 14, yard.max_x, yard.min_z - 1),
        Dir::East => Rect::new(yard.max_x + 1, yard.min_z, yard.max_x + 14, yard.max_z),
        Dir::West => Rect::new(yard.min_x - 14, yard.min_z, yard.min_x - 1, yard.max_z),
    }
}

fn siege_works_blocked(occ: &Occupancy, castle: Rect, town: Rect, x: i32, z: i32) -> bool {
    if castle.contains(x, z) || town.contains(x, z) {
        return true;
    }
    let kind = occ.kind(x, z);
    kind.is_castle()
        || matches!(
            kind,
            CellKind::Building
                | CellKind::TownWall
                | CellKind::TownTower
                | CellKind::TownGate
                | CellKind::Palisade
                | CellKind::PalisadeWalk
                | CellKind::PalisadeGate
                | CellKind::WindSail
                | CellKind::Ship
        )
}

fn paint_siege_earthworks(occ: &mut Occupancy, yard: Rect, castle: Rect, town: Rect) {
    let bank = yard.inflate(2);
    let ditch = yard.inflate(4);
    for z in bank.min_z..=bank.max_z {
        for x in bank.min_x..=bank.max_x {
            if yard.contains(x, z) || siege_works_blocked(occ, castle, town, x, z) {
                continue;
            }
            occ.set(x, z, CellKind::MineSpoil, true);
        }
    }
    for z in ditch.min_z..=ditch.max_z {
        for x in ditch.min_x..=ditch.max_x {
            if bank.contains(x, z) || siege_works_blocked(occ, castle, town, x, z) {
                continue;
            }
            occ.set(x, z, CellKind::SiegeTrench, true);
        }
    }
}

fn paint_siege_trebuchets(occ: &mut Occupancy, yard: Rect, face: Dir, castle: Rect, town: Rect) {
    let (cx, cz) = yard.center();
    let pads = match face {
        Dir::South => [
            Rect::new(
                yard.min_x + 4,
                yard.max_z + 5,
                yard.min_x + 6,
                yard.max_z + 13,
            ),
            Rect::new(cx - 1, yard.max_z + 5, cx + 1, yard.max_z + 13),
            Rect::new(
                yard.max_x - 6,
                yard.max_z + 5,
                yard.max_x - 4,
                yard.max_z + 13,
            ),
        ],
        Dir::North => [
            Rect::new(
                yard.min_x + 4,
                yard.min_z - 13,
                yard.min_x + 6,
                yard.min_z - 5,
            ),
            Rect::new(cx - 1, yard.min_z - 13, cx + 1, yard.min_z - 5),
            Rect::new(
                yard.max_x - 6,
                yard.min_z - 13,
                yard.max_x - 4,
                yard.min_z - 5,
            ),
        ],
        Dir::East => [
            Rect::new(
                yard.max_x + 5,
                yard.min_z + 4,
                yard.max_x + 13,
                yard.min_z + 6,
            ),
            Rect::new(yard.max_x + 5, cz - 1, yard.max_x + 13, cz + 1),
            Rect::new(
                yard.max_x + 5,
                yard.max_z - 6,
                yard.max_x + 13,
                yard.max_z - 4,
            ),
        ],
        Dir::West => [
            Rect::new(
                yard.min_x - 13,
                yard.min_z + 4,
                yard.min_x - 5,
                yard.min_z + 6,
            ),
            Rect::new(yard.min_x - 13, cz - 1, yard.min_x - 5, cz + 1),
            Rect::new(
                yard.min_x - 13,
                yard.max_z - 6,
                yard.min_x - 5,
                yard.max_z - 4,
            ),
        ],
    };
    for pad in pads {
        if !occ.bounds.contains(pad.min_x, pad.min_z) || !occ.bounds.contains(pad.max_x, pad.max_z)
        {
            continue;
        }
        let mut blocked = false;
        for z in pad.min_z..=pad.max_z {
            for x in pad.min_x..=pad.max_x {
                if siege_works_blocked(occ, castle, town, x, z) {
                    blocked = true;
                }
            }
        }
        if !blocked {
            occ.fill(pad, CellKind::SiegeTreb, true);
        }
    }
}

fn paint_siege_camp_interior(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    yard: Rect,
    face: Dir,
    lots: &mut Vec<Lot>,
    seed: u64,
) {
    let inner = yard.deflate(2);
    let (cx, cz) = inner.center();
    let command = match face.opposite() {
        Dir::North => Rect::new(cx - 3, inner.min_z, cx + 3, inner.min_z + 4),
        Dir::South => Rect::new(cx - 3, inner.max_z - 4, cx + 3, inner.max_z),
        Dir::West => Rect::new(inner.min_x, cz - 3, inner.min_x + 4, cz + 3),
        Dir::East => Rect::new(inner.max_x - 4, cz - 3, inner.max_x, cz + 3),
    };
    occ.fill(command, CellKind::WarTent, true);
    match face {
        Dir::South | Dir::North => {
            let z0 = if face == Dir::South {
                inner.min_z + 6
            } else {
                inner.max_z - 10
            };
            for row in 0..2 {
                for col in 0..4 {
                    let x0 = inner.min_x + 1 + col * 7;
                    let z = z0 + row * 5;
                    let pad = Rect::new(x0, z, x0 + 4, z + 3);
                    if !pad.intersects(command) {
                        occ.fill(pad, CellKind::Tent, true);
                    }
                }
            }
        }
        Dir::East | Dir::West => {
            let x0 = if face == Dir::East {
                inner.min_x + 6
            } else {
                inner.max_x - 10
            };
            for row in 0..2 {
                for col in 0..4 {
                    let z0 = inner.min_z + 1 + col * 7;
                    let x = x0 + row * 5;
                    let pad = Rect::new(x, z0, x + 3, z0 + 4);
                    if !pad.intersects(command) {
                        occ.fill(pad, CellKind::Tent, true);
                    }
                }
            }
        }
    }
    let cook = match face {
        Dir::South => Rect::new(cx - 1, inner.max_z - 4, cx + 1, inner.max_z - 2),
        Dir::North => Rect::new(cx - 1, inner.min_z + 2, cx + 1, inner.min_z + 4),
        Dir::East => Rect::new(inner.max_x - 4, cz - 1, inner.max_x - 2, cz + 1),
        Dir::West => Rect::new(inner.min_x + 2, cz - 1, inner.min_x + 4, cz + 1),
    };
    occ.fill(cook, CellKind::CampCourt, true);
    let smith = match face {
        Dir::South => Rect::new(
            inner.min_x,
            inner.max_z - 8,
            inner.min_x + 8,
            inner.max_z - 2,
        ),
        Dir::North => Rect::new(
            inner.min_x,
            inner.min_z + 2,
            inner.min_x + 8,
            inner.min_z + 8,
        ),
        Dir::East => Rect::new(
            inner.max_x - 8,
            inner.min_z,
            inner.max_x - 2,
            inner.min_z + 8,
        ),
        Dir::West => Rect::new(
            inner.min_x + 2,
            inner.min_z,
            inner.min_x + 8,
            inner.min_z + 8,
        ),
    };
    if !smith.intersects(command) && !smith.intersects(cook) {
        let _ = force_lot_poi(occ, grid, lots, seed, BuildingKind::Blacksmith, smith, face);
    }
}

fn find_siege_camp_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    castle: Rect,
    keep_out: Rect,
    scenes: &[Scene],
    rng: &mut TownRng,
) -> Option<Rect> {
    let (kx, kz) = castle.center();
    let tourney = scenes.iter().find(|s| s.kind == SceneKind::Tourney);
    let mut best = None;
    let mut best_score = i32::MIN;
    for &(w, d) in &[(36, 28), (32, 24)] {
        let mut z = search.min_z + 4;
        while z + d < search.max_z {
            let mut x = search.min_x + 4;
            while x + w < search.max_x {
                let rect = Rect::new(x, z, x + w - 1, z + d - 1);
                x += 8;
                if town.inflate(2).intersects(rect) || keep_out.intersects(rect) {
                    continue;
                }
                if near_gothic(occ, rect) {
                    continue;
                }
                let face = gate_face_toward(rect, castle);
                if siege_face_gap(rect, face, castle) < 14 {
                    continue;
                }
                let works = union_scene_rect(rect.inflate(4), siege_treb_apron(rect, face));
                if !site_ok(occ, grid, rect, 14) {
                    continue;
                }
                if let Some(lists) = tourney
                    && lists.rect.inflate(8).intersects(works)
                {
                    continue;
                }
                if scenes.iter().any(|scene| {
                    matches!(
                        scene.kind,
                        SceneKind::PillagerCamp
                            | SceneKind::Tourney
                            | SceneKind::Manor
                            | SceneKind::Harbour
                    ) && scene.rect.inflate(8).intersects(works)
                }) {
                    continue;
                }
                let mut wet = 0;
                for zz in works.min_z..=works.max_z {
                    for xx in works.min_x..=works.max_x {
                        if !grid.is_dry(xx, zz) {
                            wet += 1;
                        }
                    }
                }
                if wet > 22 {
                    continue;
                }
                let (cx, cz) = rect.center();
                let dist = (cx - kx).abs() + (cz - kz).abs();
                let beside = i32::from(castle.inflate(40).intersects(rect)) * 90;
                let opposite = tourney.map_or(0, |lists| {
                    let (tx, tz) = lists.rect.center();
                    i32::from(
                        (cx - kx).signum() != (tx - kx).signum()
                            || (cz - kz).signum() != (tz - kz).signum(),
                    ) * 40
                });
                let jitter = rng.gen_range(0, 5);
                let score = 800 - dist / 2 + beside + opposite + jitter - wet / 3;
                if score > best_score {
                    best_score = score;
                    best = Some(rect);
                }
            }
            z += 8;
        }
        if best.is_some() {
            break;
        }
    }
    best
}

fn find_tourney_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    castle: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    max_relief: i32,
    rng: &mut TownRng,
) -> Option<Rect> {
    let (kx, kz) = castle.center();
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 4;
    while z + d < search.max_z {
        let mut x = search.min_x + 4;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 8;
            if town.inflate(2).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if near_gothic(occ, rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, max_relief) {
                continue;
            }
            let ring = rect.inflate(8);
            let mut wet = 0;
            for zz in ring.min_z..=ring.max_z {
                for xx in ring.min_x..=ring.max_x {
                    if !grid.is_dry(xx, zz) {
                        wet += 1;
                    }
                }
            }
            if wet > 24 {
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let (cx, cz) = rect.center();
            let dist = (cx - kx).abs() + (cz - kz).abs();
            let beside = i32::from(castle.inflate(8).intersects(rect)) * 80;
            let jitter = rng.gen_range(0, 4);
            let score = 900 - (hi - lo) * 10 - dist / 3 + beside + jitter - wet / 4;
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 8;
    }
    best
}

fn paint_forge_yards(occ: &mut Occupancy, lots: &[Lot]) {
    for lot in lots {
        if !matches!(lot.kind, BuildingKind::Blacksmith | BuildingKind::Tavern) {
            continue;
        }
        let pad = if lot.kind == BuildingKind::Blacksmith {
            2
        } else {
            1
        };
        let yard = lot.rect.inflate(pad);
        for z in yard.min_z..=yard.max_z {
            for x in yard.min_x..=yard.max_x {
                if lot.rect.contains(x, z) {
                    continue;
                }
                if occ.kind(x, z) == CellKind::Empty {
                    occ.set(
                        x,
                        z,
                        if lot.kind == BuildingKind::Blacksmith {
                            CellKind::BarnYard
                        } else {
                            CellKind::Green
                        },
                        false,
                    );
                }
            }
        }
    }
}

thread_local! {
    static SLOPE_REJECTS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

pub(crate) fn reset_slope_rejects() {
    SLOPE_REJECTS.with(|cell| cell.set(0));
}

pub(crate) fn take_slope_rejects() -> u32 {
    SLOPE_REJECTS.with(std::cell::Cell::take)
}

fn note_slope_reject() {
    SLOPE_REJECTS.with(|cell| cell.set(cell.get() + 1));
}

fn lot_allows_steep(kind: BuildingKind) -> bool {
    matches!(
        kind,
        BuildingKind::StiltHouse
            | BuildingKind::FishMarket
            | BuildingKind::Watermill
            | BuildingKind::Cathedral
            | BuildingKind::Monastery
            | BuildingKind::Watchtower
            | BuildingKind::TownHall
            | BuildingKind::Chapel
    )
}

fn hillside_cottage_fits(rect: Rect) -> bool {
    rect.width() >= 5 && rect.depth() >= 5
}

fn rotated_lot_rect(rect: Rect) -> Rect {
    Rect::new(
        rect.min_x,
        rect.min_z,
        rect.min_x + rect.depth() - 1,
        rect.min_z + rect.width() - 1,
    )
}

fn leftover_lot_rect(original: Rect, fitted: Rect) -> Option<Rect> {
    if fitted.min_x == original.min_x
        && fitted.min_z == original.min_z
        && fitted.max_z == original.max_z
        && fitted.max_x < original.max_x
    {
        let start = fitted.max_x + 1 + Occupancy::LOT_CLEARANCE;
        if start <= original.max_x {
            return Some(Rect::new(
                start,
                original.min_z,
                original.max_x,
                original.max_z,
            ));
        }
    }
    if fitted.min_x == original.min_x
        && fitted.min_z == original.min_z
        && fitted.max_x == original.max_x
        && fitted.max_z < original.max_z
    {
        let start = fitted.max_z + 1 + Occupancy::LOT_CLEARANCE;
        if start <= original.max_z {
            return Some(Rect::new(
                original.min_x,
                start,
                original.max_x,
                original.max_z,
            ));
        }
    }
    None
}

fn lot_fits_kind(kind: BuildingKind, rect: Rect) -> bool {
    let (w, d) = kind.size();
    (rect.width() >= w && rect.depth() >= d) || (rect.width() >= d && rect.depth() >= w)
}

/// Rotate or shrink a house lot whose relief is over [`MAX_LOT_RELIEF`].
fn fit_rect_to_slope(occ: &Occupancy, grid: &HeightGrid, rect: Rect) -> Option<Rect> {
    if grid.rect_relief(rect) <= MAX_LOT_RELIEF {
        return Some(rect);
    }
    let rotated = rotated_lot_rect(rect);
    if occ.bounds.contains(rotated.min_x, rotated.min_z)
        && occ.bounds.contains(rotated.max_x, rotated.max_z)
        && grid.rect_relief(rotated) <= MAX_LOT_RELIEF
    {
        return Some(rotated);
    }
    let w = rect.width();
    let d = rect.depth();
    if w >= d && w >= 8 {
        let half = Rect::new(rect.min_x, rect.min_z, rect.min_x + w / 2 - 1, rect.max_z);
        if grid.rect_relief(half) <= MAX_LOT_RELIEF {
            return Some(half);
        }
        let other = Rect::new(rect.max_x - w / 2 + 1, rect.min_z, rect.max_x, rect.max_z);
        if grid.rect_relief(other) <= MAX_LOT_RELIEF {
            return Some(other);
        }
    }
    if d >= 8 {
        let half = Rect::new(rect.min_x, rect.min_z, rect.max_x, rect.min_z + d / 2 - 1);
        if grid.rect_relief(half) <= MAX_LOT_RELIEF {
            return Some(half);
        }
        let other = Rect::new(rect.min_x, rect.max_z - d / 2 + 1, rect.max_x, rect.max_z);
        if grid.rect_relief(other) <= MAX_LOT_RELIEF {
            return Some(other);
        }
    }
    for width in [6, 5] {
        if w >= width {
            let bay = Rect::new(rect.min_x, rect.min_z, rect.min_x + width - 1, rect.max_z);
            if grid.rect_relief(bay) <= MAX_LOT_RELIEF {
                return Some(bay);
            }
            let bay = Rect::new(rect.max_x - width + 1, rect.min_z, rect.max_x, rect.max_z);
            if grid.rect_relief(bay) <= MAX_LOT_RELIEF {
                return Some(bay);
            }
        }
        if d >= width {
            let bay = Rect::new(rect.min_x, rect.min_z, rect.max_x, rect.min_z + width - 1);
            if grid.rect_relief(bay) <= MAX_LOT_RELIEF {
                return Some(bay);
            }
            let bay = Rect::new(rect.min_x, rect.max_z - width + 1, rect.max_x, rect.max_z);
            if grid.rect_relief(bay) <= MAX_LOT_RELIEF {
                return Some(bay);
            }
        }
    }
    let mut z = rect.min_z;
    while z + 4 <= rect.max_z {
        let mut x = rect.min_x;
        while x + 4 <= rect.max_x {
            let pad = Rect::new(x, z, x + 4, z + 4);
            if grid.rect_relief(pad) <= MAX_LOT_RELIEF {
                return Some(pad);
            }
            x += 2;
        }
        z += 2;
    }
    note_slope_reject();
    None
}

pub(crate) fn try_lot(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
) -> Option<u16> {
    let original = rect;
    let rect = if lot_allows_steep(kind) {
        rect
    } else {
        fit_rect_to_slope(occ, grid, rect)?
    };
    let kind = if !lot_allows_steep(kind) && !lot_fits_kind(kind, rect) {
        if hillside_cottage_fits(rect) {
            BuildingKind::Cottage
        } else {
            note_slope_reject();
            return None;
        }
    } else {
        kind
    };
    let id = try_lot_at(occ, grid, lots, seed, kind, rect, facing)?;
    if rect != original
        && !lot_allows_steep(kind)
        && let Some(other) = leftover_lot_rect(original, rect)
        && hillside_cottage_fits(other)
        && grid.rect_relief(other) <= MAX_LOT_RELIEF
        && occ.building_clearance(other, Occupancy::LOT_CLEARANCE)
        && footprints_clear(lots, other, Occupancy::LOT_CLEARANCE)
    {
        let leftover_kind = if lot_fits_kind(kind, other) {
            kind
        } else {
            BuildingKind::Cottage
        };
        let _ = try_lot_at(occ, grid, lots, seed, leftover_kind, other, facing);
    }
    Some(id)
}

fn try_lot_at(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
) -> Option<u16> {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return None;
    }
    if kind == BuildingKind::Watermill {
        if !grid.rect_is_dry(rect) {
            return None;
        }
    } else if matches!(kind, BuildingKind::StiltHouse | BuildingKind::FishMarket) {
        if !grid.rect_is_stiltable(rect) && !grid.rect_is_buildable(rect) {
            return None;
        }
    } else if lot_allows_steep(kind) {
        if !grid.rect_is_poi_buildable(rect) {
            return None;
        }
    } else if !grid.rect_is_buildable(rect) {
        return None;
    }
    if kind != BuildingKind::Windmill && rect_hits_mill_sail(lots, rect) {
        return None;
    }
    if lots.iter().any(|lot| lot.rect.intersects(rect)) {
        return None;
    }
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            let kind = occ.kind(x, z);
            if kind.is_castle()
                || kind.is_road_surface()
                || matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Well
                        | CellKind::Fountain
                        | CellKind::Tent
                        | CellKind::WarTent
                        | CellKind::WindSail
                        | CellKind::MineHead
                        | CellKind::MineRail
                        | CellKind::MineSpoil
                        | CellKind::LootPile
                        | CellKind::Wagon
                        | CellKind::Beacon
                        | CellKind::Ford
                        | CellKind::Weir
                        | CellKind::CutStone
                        | CellKind::HerbGarden
                        | CellKind::Maypole
                        | CellKind::MarketCross
                        | CellKind::Pillory
                        | CellKind::Gallows
                        | CellKind::StandingStone
                        | CellKind::Ropewalk
                        | CellKind::Slipway
                        | CellKind::Sawpit
                        | CellKind::Ruin
                        | CellKind::Palisade
                        | CellKind::PalisadeWalk
                        | CellKind::PalisadeGate
                        | CellKind::Ship
                        | CellKind::TourneyList
                        | CellKind::TourneyStand
                        | CellKind::Quay
                        | CellKind::Crane
                        | CellKind::Boat
                        | CellKind::MineAdit
                        | CellKind::Burnt
                        | CellKind::Breakwater
                        | CellKind::SiegeTrench
                        | CellKind::CityDitch
                        | CellKind::WaterWheel
                        | CellKind::MillRace
                        | CellKind::Sluice
                        | CellKind::Retaining
                        | CellKind::Vine
                        | CellKind::Lighthouse
                        | CellKind::Shrine
                        | CellKind::FieldWall
                        | CellKind::CathedralNave
                        | CellKind::CathedralTransept
                        | CellKind::CathedralChoir
                        | CellKind::CathedralTower
                        | CellKind::CathedralButtress
                )
            {
                return None;
            }
        }
    }
    let id = lots.iter().map(|lot| lot.id).max().unwrap_or(0) + 1;
    let lot = Lot::new(id, kind, rect, facing, seed ^ (u64::from(id) << 8));
    occ.fill_building(rect, id, true);
    if !matches!(
        kind,
        BuildingKind::Watchtower
            | BuildingKind::Outpost
            | BuildingKind::BellTower
            | BuildingKind::Windmill
            | BuildingKind::Watermill
    ) {
        paint_eaves(occ, rect);
    }
    lots.push(lot);
    Some(id)
}

fn footprints_clear(lots: &[Lot], rect: Rect, pad: i32) -> bool {
    lots.iter()
        .all(|lot| rect_chebyshev_gap(lot.rect, rect) >= pad)
}

pub(crate) fn try_lot_spaced(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
) -> Option<u16> {
    let fitted = if lot_allows_steep(kind) {
        rect
    } else {
        fit_rect_to_slope(occ, grid, rect)?
    };
    if !occ.building_clearance(fitted, Occupancy::LOT_CLEARANCE)
        || !footprints_clear(lots, fitted, Occupancy::LOT_CLEARANCE)
    {
        return None;
    }
    try_lot(occ, grid, lots, seed, kind, rect, facing)
}

pub(crate) fn force_lot(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
) -> Option<u16> {
    let original = rect;
    let rect = if lot_allows_steep(kind) {
        rect
    } else {
        fit_rect_to_slope(occ, grid, rect)?
    };
    let kind =
        if !lot_allows_steep(kind) && !lot_fits_kind(kind, rect) && hillside_cottage_fits(rect) {
            BuildingKind::Cottage
        } else {
            kind
        };
    let id = force_lot_at(occ, grid, lots, seed, kind, rect, facing, false)?;
    if rect != original
        && !lot_allows_steep(kind)
        && let Some(other) = leftover_lot_rect(original, rect)
        && hillside_cottage_fits(other)
        && grid.rect_relief(other) <= MAX_LOT_RELIEF
        && occ.building_clearance(other, Occupancy::LOT_CLEARANCE)
        && footprints_clear(lots, other, Occupancy::LOT_CLEARANCE)
    {
        let leftover_kind = if lot_fits_kind(kind, other) {
            kind
        } else {
            BuildingKind::Cottage
        };
        let _ = force_lot_at(occ, grid, lots, seed, leftover_kind, other, facing, false);
    }
    Some(id)
}

/// Scene pad that may sit on a riverbank: skip house-lot relief 4.
pub(crate) fn force_lot_poi(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
) -> Option<u16> {
    force_lot_at(occ, grid, lots, seed, kind, rect, facing, true)
}

fn force_lot_at(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
    allow_poi: bool,
) -> Option<u16> {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return None;
    }
    if kind == BuildingKind::Watermill || kind == BuildingKind::Stall {
        if !grid.rect_is_dry(rect) {
            return None;
        }
    } else if matches!(kind, BuildingKind::StiltHouse | BuildingKind::FishMarket) {
        if !grid.rect_is_stiltable(rect) && !grid.rect_is_buildable(rect) {
            return None;
        }
    } else if lot_allows_steep(kind) || allow_poi {
        if !grid.rect_is_poi_buildable(rect) {
            return None;
        }
    } else if !grid.rect_is_buildable(rect) {
        return None;
    }
    if kind != BuildingKind::Windmill && rect_hits_mill_sail(lots, rect) {
        return None;
    }
    if lots.iter().any(|lot| lot.rect.intersects(rect)) {
        return None;
    }
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            let kind = occ.kind(x, z);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::Building
                        | CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Well
                        | CellKind::WindSail
                        | CellKind::Ship
                        | CellKind::Boat
                        | CellKind::Quay
                        | CellKind::Crane
                        | CellKind::MineAdit
                        | CellKind::MineHead
                        | CellKind::LootPile
                        | CellKind::Wagon
                        | CellKind::Beacon
                        | CellKind::Ford
                        | CellKind::Weir
                        | CellKind::CutStone
                        | CellKind::HerbGarden
                        | CellKind::Maypole
                        | CellKind::MarketCross
                        | CellKind::Pillory
                        | CellKind::Gallows
                        | CellKind::StandingStone
                        | CellKind::Ropewalk
                        | CellKind::Slipway
                        | CellKind::Sawpit
                        | CellKind::Ruin
                        | CellKind::Palisade
                        | CellKind::PalisadeWalk
                        | CellKind::PalisadeGate
                        | CellKind::Burnt
                        | CellKind::Breakwater
                        | CellKind::SiegeTrench
                        | CellKind::CityDitch
                        | CellKind::WaterWheel
                        | CellKind::MillRace
                        | CellKind::Sluice
                        | CellKind::Retaining
                        | CellKind::Vine
                        | CellKind::Lighthouse
                        | CellKind::Shrine
                        | CellKind::FieldWall
                        | CellKind::CathedralNave
                        | CellKind::CathedralTransept
                        | CellKind::CathedralChoir
                        | CellKind::CathedralTower
                        | CellKind::CathedralButtress
                )
            {
                return None;
            }
        }
    }
    let id = lots.iter().map(|lot| lot.id).max().unwrap_or(0) + 1;
    let lot_seed = seed ^ (u64::from(id) << 8);
    let lot = if allow_poi {
        Lot::plain_new(id, kind, rect, facing, lot_seed)
    } else {
        Lot::new(id, kind, rect, facing, lot_seed)
    };
    occ.fill_building(rect, id, true);
    if !matches!(
        kind,
        BuildingKind::Watchtower
            | BuildingKind::Outpost
            | BuildingKind::BellTower
            | BuildingKind::Windmill
            | BuildingKind::Watermill
            | BuildingKind::Stall
    ) {
        paint_eaves(occ, rect);
    }
    lots.push(lot);
    Some(id)
}

pub(crate) fn force_lot_spaced(
    occ: &mut Occupancy,
    grid: &HeightGrid,
    lots: &mut Vec<Lot>,
    seed: u64,
    kind: BuildingKind,
    rect: Rect,
    facing: Dir,
) -> Option<u16> {
    let fitted = if lot_allows_steep(kind) {
        rect
    } else {
        fit_rect_to_slope(occ, grid, rect)?
    };
    if !occ.building_clearance(fitted, Occupancy::LOT_CLEARANCE)
        || !footprints_clear(lots, fitted, Occupancy::LOT_CLEARANCE)
    {
        return None;
    }
    force_lot(occ, grid, lots, seed, kind, rect, facing)
}

fn fill_green(occ: &mut Occupancy, rect: Rect, kind: CellKind) {
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            if occ.kind(x, z) == CellKind::Green {
                occ.set(x, z, kind, true);
            }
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

fn near_settlement(occ: &Occupancy, rect: Rect, gap: i32) -> bool {
    let pad = rect.inflate(gap);
    let min_x = pad.min_x.max(occ.bounds.min_x);
    let max_x = pad.max_x.min(occ.bounds.max_x);
    let min_z = pad.min_z.max(occ.bounds.min_z);
    let max_z = pad.max_z.min(occ.bounds.max_z);
    let mut poi = 0u32;
    let mut z = min_z;
    while z <= max_z {
        let mut x = min_x;
        while x <= max_x {
            match occ.kind(x, z) {
                CellKind::Palisade
                | CellKind::PalisadeGate
                | CellKind::PalisadeWalk
                | CellKind::Tent
                | CellKind::WarTent
                | CellKind::Cage
                | CellKind::Ruin
                | CellKind::WatchPost
                | CellKind::Beacon
                | CellKind::Gallows
                | CellKind::StandingStone
                | CellKind::Lighthouse
                | CellKind::FortressWall
                | CellKind::SiegeTreb
                | CellKind::SiegeRam => poi += 1,
                _ => {}
            }
            // Hinterland camps and ruins must not stack. The walled town is
            // already excluded by keep-out; counting its curtain or lots here
            // starved every nearby mill, chapel and quay.
            if poi >= 8 {
                return true;
            }
            x += 4;
        }
        z += 4;
    }
    false
}

fn site_ok(occ: &Occupancy, grid: &HeightGrid, rect: Rect, max_relief: i32) -> bool {
    if !occ.bounds.contains(rect.min_x, rect.min_z) || !occ.bounds.contains(rect.max_x, rect.max_z)
    {
        return false;
    }
    if !occ.is_free(rect) {
        return false;
    }
    if !grid.rect_is_dry(rect) {
        return false;
    }
    let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
    hi - lo <= max_relief && lo > grid.sea_level + 1
}

fn find_cathedral_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    rng: &mut TownRng,
) -> Option<Rect> {
    for &(w, d) in &[(42, 34), (38, 30), (34, 26), (30, 24)] {
        if let Some(rect) = find_gentle_site(occ, grid, search, town, keep_out, w, d, 32, rng) {
            return Some(rect);
        }
    }
    None
}

fn find_gentle_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    max_relief: i32,
    rng: &mut TownRng,
) -> Option<Rect> {
    let (tx, tz) = town.center();
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 4;
    while z + d < search.max_z {
        let mut x = search.min_x + 4;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 8;
            if town.inflate(2).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if near_gothic(occ, rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, max_relief) {
                continue;
            }
            let (lo, hi) = grid.range(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let (cx, cz) = rect.center();
            let dist = (cx - tx).abs() + (cz - tz).abs();
            let jitter = rng.gen_range(0, 4);
            let score = 800 - (hi - lo) * 14 - dist / 6 + jitter;
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 8;
    }
    best
}

fn find_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    prefer_high: bool,
    rng: &mut TownRng,
) -> Option<Rect> {
    find_site_kind(
        occ,
        grid,
        search,
        town,
        keep_out,
        w,
        d,
        prefer_high,
        false,
        rng,
    )
}

fn find_inland_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    prefer_high: bool,
    rng: &mut TownRng,
) -> Option<Rect> {
    find_site_kind(
        occ,
        grid,
        search,
        town,
        keep_out,
        w,
        d,
        prefer_high,
        true,
        rng,
    )
}

fn find_site_kind(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    prefer_high: bool,
    inland: bool,
    rng: &mut TownRng,
) -> Option<Rect> {
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 6;
    while z + d < search.max_z {
        let mut x = search.min_x + 6;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += w.max(10);
            if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if near_gothic(occ, rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, 10) {
                continue;
            }
            if inland && !rect_is_inland(grid, rect, 8) {
                continue;
            }
            let mean = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let jitter = rng.gen_range(0, 6);
            let score = if prefer_high { mean } else { 80 - mean.abs() } + jitter;
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += d.max(8);
    }
    best
}

fn find_site_near_road(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    rng: &mut TownRng,
) -> Option<Rect> {
    find_site_near_road_kind(occ, grid, search, town, keep_out, w, d, false, rng)
}

fn find_inland_site_near_road(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    rng: &mut TownRng,
) -> Option<Rect> {
    find_site_near_road_kind(occ, grid, search, town, keep_out, w, d, true, rng)
}

fn find_site_near_road_kind(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    inland: bool,
    rng: &mut TownRng,
) -> Option<Rect> {
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 8;
    while z + d < search.max_z {
        let mut x = search.min_x + 8;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 12;
            if town.inflate(10).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, 7) {
                continue;
            }
            if inland && !rect_is_inland(grid, rect, 8) {
                continue;
            }
            let road = near_road(occ, rect);
            let score = i32::from(road) * 40 + rng.gen_range(0, 5);
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 10;
    }
    best
}

fn rect_is_inland(grid: &HeightGrid, rect: Rect, pad: i32) -> bool {
    let r = rect.inflate(pad);
    for z in r.min_z..=r.max_z {
        for x in r.min_x..=r.max_x {
            if !grid.is_dry(x, z) {
                return false;
            }
        }
    }
    true
}

fn coastal_wet_sides(grid: &HeightGrid, rect: Rect) -> i32 {
    let mut sides = 0;
    let mut north = 0;
    for x in rect.min_x..=rect.max_x {
        for z in (rect.min_z - 6)..rect.min_z {
            if !grid.is_dry(x, z) {
                north += 1;
            }
        }
    }
    if north >= 8 {
        sides += 1;
    }
    let mut south = 0;
    for x in rect.min_x..=rect.max_x {
        for z in (rect.max_z + 1)..=(rect.max_z + 6) {
            if !grid.is_dry(x, z) {
                south += 1;
            }
        }
    }
    if south >= 8 {
        sides += 1;
    }
    let mut west = 0;
    for z in rect.min_z..=rect.max_z {
        for x in (rect.min_x - 6)..rect.min_x {
            if !grid.is_dry(x, z) {
                west += 1;
            }
        }
    }
    if west >= 8 {
        sides += 1;
    }
    let mut east = 0;
    for z in rect.min_z..=rect.max_z {
        for x in (rect.max_x + 1)..=(rect.max_x + 6) {
            if !grid.is_dry(x, z) {
                east += 1;
            }
        }
    }
    if east >= 8 {
        sides += 1;
    }
    sides
}

fn find_headland_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
) -> Option<Rect> {
    let mut best = None;
    let mut best_score = i32::MIN;
    let mut z = search.min_z + 4;
    while z + d < search.max_z {
        let mut x = search.min_x + 4;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 8;
            if town.inflate(8).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if !site_ok(occ, grid, rect, 12) {
                continue;
            }
            let sides = coastal_wet_sides(grid, rect);
            if sides < 2 {
                continue;
            }
            let mut wet = 0;
            let ring = rect.inflate(6);
            for zz in ring.min_z..=ring.max_z {
                for xx in ring.min_x..=ring.max_x {
                    if !grid.is_dry(xx, zz) {
                        wet += 1;
                    }
                }
            }
            if wet < 8 {
                continue;
            }
            let h = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
            let score = h * 3 + wet + sides * 20;
            if score > best_score {
                best_score = score;
                best = Some(rect);
            }
        }
        z += 8;
    }
    best
}

fn find_peak_site(
    occ: &Occupancy,
    grid: &HeightGrid,
    search: Rect,
    town: Rect,
    keep_out: Rect,
    w: i32,
    d: i32,
    gap: i32,
    rng: &mut TownRng,
) -> Option<Rect> {
    let mut best = None;
    let mut best_h = i32::MIN;
    let mut z = search.min_z + 4;
    while z + d < search.max_z {
        let mut x = search.min_x + 4;
        while x + w < search.max_x {
            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
            x += 8;
            if town.inflate(12).intersects(rect) || keep_out.intersects(rect) {
                continue;
            }
            if gap > 0 && !occ.is_free(rect.inflate(gap)) {
                continue;
            }
            if !site_ok(occ, grid, rect, 12) {
                continue;
            }
            let h = grid.mean(rect.min_x, rect.min_z, rect.max_x, rect.max_z) + rng.gen_range(0, 3);
            if h > best_h {
                best_h = h;
                best = Some(rect);
            }
        }
        z += 8;
    }
    best
}

fn near_road(occ: &Occupancy, rect: Rect) -> bool {
    let ring = rect.inflate(4);
    for z in ring.min_z..=ring.max_z {
        for x in ring.min_x..=ring.max_x {
            if matches!(
                occ.kind(x, z),
                CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
                    | CellKind::Bridge
            ) {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::height::HeightGrid;
    use crate::info::{SpawnRole, TownInfo};
    use crate::palette::PaletteKind;
    use crate::plan::build_plan;
    use crate::town::town_in_cell;

    fn settlement_scene(kind: SceneKind) -> bool {
        matches!(
            kind,
            SceneKind::Hamlet
                | SceneKind::Farmstead
                | SceneKind::Monastery
                | SceneKind::Manor
                | SceneKind::Vineyard
                | SceneKind::CathedralCity
                | SceneKind::MountainFortress
                | SceneKind::Mine
                | SceneKind::HuntingLodge
                | SceneKind::MillHamlet
                | SceneKind::WalledMarket
                | SceneKind::RoadsideInn
                | SceneKind::PillagerCamp
                | SceneKind::PillagerStronghold
                | SceneKind::RuinedCastle
                | SceneKind::Harbour
                | SceneKind::Frontier
                | SceneKind::Gorge
                | SceneKind::Caravanserai
                | SceneKind::BanditWarCamp
                | SceneKind::Riverside
        )
    }

    #[test]
    fn hinterland_has_scenes_and_spawn_points() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            14,
            8,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(
            plan.scenes.len() >= 4,
            "expected hinterland scenes, got {}",
            plan.scenes.len()
        );
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Farmstead)
                || kinds.contains(&SceneKind::Orchard)
                || kinds.contains(&SceneKind::Pasture),
            "missing farms: {kinds:?}"
        );
        let info = TownInfo::from_plan(&plan);
        assert!(info.spawns.iter().any(|s| s.role == SpawnRole::VillagerBed));
        assert!(info.spawns.iter().any(|s| s.role == SpawnRole::Gate));
        assert!(info.spawns.iter().any(|s| s.role == SpawnRole::RallyMarket));
        assert!(info.spawns.iter().any(|s| s.role == SpawnRole::RallyKeep));
        assert!(info.spawns.iter().any(|s| s.role == SpawnRole::Workstation));
        assert!(info.spawns.iter().any(|s| s.role == SpawnRole::GuardPost));
        let json = info.to_json().unwrap();
        let back: TownInfo = serde_json::from_str(&json).unwrap();
        assert_eq!(back.spawns.len(), info.spawns.len());
        assert_eq!(back.scenes.len(), info.scenes.len());
    }

    #[test]
    fn round8_cathedral_camp_and_sails() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            14,
            8,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        if let Some(camp) = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::PillagerCamp)
        {
            let mut tents = 0;
            let mut war = 0;
            let mut treb = 0;
            let mut ram = 0;
            let mut palisade = 0;
            let mut walk = 0;
            let mut perimeter = 0;
            for z in camp.rect.min_z..=camp.rect.max_z {
                for x in camp.rect.min_x..=camp.rect.max_x {
                    if camp.rect.on_edge(x, z) {
                        perimeter += 1;
                    }
                    match plan.occ.kind(x, z) {
                        CellKind::Tent => tents += 1,
                        CellKind::WarTent => war += 1,
                        CellKind::SiegeTreb => treb += 1,
                        CellKind::SiegeRam => ram += 1,
                        CellKind::Palisade => palisade += 1,
                        CellKind::PalisadeWalk => walk += 1,
                        _ => {}
                    }
                }
            }
            assert!(tents >= 12, "camp tents {tents}");
            assert!(war >= 8, "war tent {war}");
            assert!(treb >= 8, "trebuchet {treb}");
            assert!(ram >= 6, "ram {ram}");
            assert!(walk >= 16, "palisade walk {walk}");
            assert!(
                palisade * 2 <= perimeter + 8,
                "palisade should be staked, palisade={palisade} perimeter={perimeter}"
            );
            assert!(
                plan.lots
                    .iter()
                    .any(|lot| lot.kind == BuildingKind::Outpost)
            );
        }
        let mills: Vec<_> = plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Windmill)
            .collect();
        if !mills.is_empty() {
            let mut sail_n = 0;
            let mut on_x = 0;
            for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
                for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                    if plan.occ.kind(x, z) != CellKind::WindSail {
                        continue;
                    }
                    sail_n += 1;
                    if mills.iter().any(|lot| {
                        let (cx, cz) = lot.rect.center();
                        let dx = x - cx;
                        let dz = z - cz;
                        dx != 0
                            && dz != 0
                            && (dx.abs() - dz.abs()).abs() <= 1
                            && dx.abs().max(dz.abs()) <= MILL_BLADE_LEN
                    }) {
                        on_x += 1;
                    }
                }
            }
            assert!(sail_n >= 12, "windmill sails {sail_n}");
            assert_eq!(on_x, sail_n, "sails should be a connected X");
        }
        if let Some(cat) = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::Cathedral)
        {
            let mut nave = 0;
            let mut transept = 0;
            let mut choir = 0;
            let mut towers = 0;
            let mut buttress = 0;
            for z in cat.rect.min_z..=cat.rect.max_z {
                for x in cat.rect.min_x..=cat.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::CathedralNave => nave += 1,
                        CellKind::CathedralTransept => transept += 1,
                        CellKind::CathedralChoir => choir += 1,
                        CellKind::CathedralTower => towers += 1,
                        CellKind::CathedralButtress => buttress += 1,
                        _ => {}
                    }
                }
            }
            assert!(nave >= 40, "nave {nave}");
            assert!(transept >= 20, "transept {transept}");
            assert!(choir >= 12, "choir {choir}");
            assert!(towers >= 20, "towers {towers}");
            assert!(buttress >= 8, "buttresses {buttress}");
        }
        if kinds.contains(&SceneKind::Monastery) {
            let mut arcade = 0;
            for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
                for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                    if plan.occ.kind(x, z) == CellKind::Arcade {
                        arcade += 1;
                    }
                }
            }
            assert!(arcade >= 20, "cloister arcade {arcade}");
        }
        assert!(
            kinds.contains(&SceneKind::Cathedral)
                || kinds.contains(&SceneKind::MountainFortress)
                || kinds.contains(&SceneKind::Monastery)
                || kinds.contains(&SceneKind::PillagerCamp),
            "expected a round-7 scene, got {kinds:?}"
        );
    }

    #[test]
    fn round9_heroes_mines_ruins_and_biome_lots() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid.clone(), PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Cathedral) && kinds.contains(&SceneKind::MountainFortress),
            "cathedral and fortress should both place when sites exist, got {kinds:?}"
        );
        assert!(kinds.contains(&SceneKind::Mine), "missing mine: {kinds:?}");
        if let Some(ruin) = oak.scenes.iter().find(|s| s.kind == SceneKind::Ruin) {
            let mut houses = 0;
            for z in ruin.rect.min_z..=ruin.rect.max_z {
                for x in ruin.rect.min_x..=ruin.rect.max_x {
                    if oak.occ.kind(x, z) == CellKind::Ruin {
                        houses += 1;
                    }
                }
            }
            assert!(houses >= 40, "ruined village houses {houses}");
        }
        if let Some(mine) = oak.scenes.iter().find(|s| s.kind == SceneKind::Mine) {
            let mut head = 0;
            let mut rail = 0;
            let mut spoil = 0;
            for z in mine.rect.min_z..=mine.rect.max_z {
                for x in mine.rect.min_x..=mine.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::MineHead => head += 1,
                        CellKind::MineRail => rail += 1,
                        CellKind::MineSpoil => spoil += 1,
                        _ => {}
                    }
                }
            }
            assert!(head >= 16, "mine headframe {head}");
            assert!(rail >= 6, "mine rail {rail}");
            assert!(spoil >= 8, "mine spoil {spoil}");
        }
        let mills: Vec<_> = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Windmill)
            .collect();
        if let Some(mill) = mills.first() {
            let (cx, cz) = mill.rect.center();
            let mut far = 0;
            for z in oak.occ.bounds.min_z..=oak.occ.bounds.max_z {
                for x in oak.occ.bounds.min_x..=oak.occ.bounds.max_x {
                    if oak.occ.kind(x, z) != CellKind::WindSail {
                        continue;
                    }
                    let dist = (x - cx).abs().max((z - cz).abs());
                    if dist >= 8 {
                        far += 1;
                    }
                }
            }
            assert!(
                far >= 8,
                "sails should reach well outside the tower, far={far}"
            );
        }
        let spruce = build_plan(7, origin, grid.clone(), PaletteKind::Spruce);
        let spruce_long = spruce
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Longhouse)
            .count();
        let oak_long = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Longhouse)
            .count();
        assert!(
            spruce_long >= oak_long,
            "taiga should prefer longhouses, spruce={spruce_long} oak={oak_long}"
        );
        let desert = build_plan(314_159, origin, grid, PaletteKind::Sandstone);
        assert!(
            desert
                .lots
                .iter()
                .all(|lot| lot.kind != BuildingKind::Longhouse && lot.kind != BuildingKind::Timber),
            "desert towns should not place timber-frame longhouses"
        );
        assert!(
            desert
                .lots
                .iter()
                .any(|lot| lot.kind == BuildingKind::Townhouse),
            "desert towns should keep sandstone townhouses"
        );
    }

    #[test]
    fn round10_harbour_tourney_and_connected_sails() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid.clone(), PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Tourney),
            "missing tourney: {kinds:?}"
        );
        if let Some(tourney) = oak.scenes.iter().find(|s| s.kind == SceneKind::Tourney) {
            let mut lists = 0;
            let mut stands = 0;
            for z in tourney.rect.min_z..=tourney.rect.max_z {
                for x in tourney.rect.min_x..=tourney.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::TourneyList => lists += 1,
                        CellKind::TourneyStand => stands += 1,
                        _ => {}
                    }
                }
            }
            assert!(lists >= 20, "jousting lists {lists}");
            assert!(stands >= 24, "tournament stands {stands}");
        }
        let desert = build_plan(314_159, origin, grid, PaletteKind::Sandstone);
        if desert
            .scenes
            .iter()
            .any(|scene| scene.kind == SceneKind::Harbour)
        {
            let mut ships = 0;
            for z in desert.occ.bounds.min_z..=desert.occ.bounds.max_z {
                for x in desert.occ.bounds.min_x..=desert.occ.bounds.max_x {
                    if desert.occ.kind(x, z) == CellKind::Ship {
                        ships += 1;
                    }
                }
            }
            assert!(ships >= 9, "harbour cog hulls {ships}");
        }
    }

    #[test]
    fn round11_sails_harbour_mine_civic_and_capital() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(oak.capital, "cell (0,0) should be the royal capital");
        assert!(
            oak.castle.keep_masses.len() >= 5,
            "capital palace keep masses {}",
            oak.castle.keep_masses.len()
        );
        assert!(
            oak.lots
                .iter()
                .any(|lot| lot.kind == BuildingKind::TownHall),
            "missing town hall"
        );
        assert!(
            oak.lots
                .iter()
                .filter(|lot| lot.kind == BuildingKind::Stall)
                .count()
                >= 4,
            "market should be dense with stalls"
        );
        let mills: Vec<_> = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Windmill)
            .collect();
        assert!(!mills.is_empty(), "edge mill should place");
        for mill in &mills {
            let (cx, cz) = mill.rect.center();
            let mut arms = 0;
            for (sx, sz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
                let x = cx + sx * MILL_BLADE_LEN;
                let z = cz + sz * MILL_BLADE_LEN;
                if oak.occ.kind(x, z) == CellKind::WindSail {
                    arms += 1;
                }
            }
            assert_eq!(arms, 4, "all four mill arms should be full length");
            for dz in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
                for dx in -MILL_SAIL_RADIUS..=MILL_SAIL_RADIUS {
                    if dx * dx + dz * dz > MILL_SAIL_RADIUS * MILL_SAIL_RADIUS {
                        continue;
                    }
                    let x = cx + dx;
                    let z = cz + dz;
                    if mill.rect.contains(x, z) {
                        continue;
                    }
                    assert_ne!(
                        oak.occ.kind(x, z),
                        CellKind::Building,
                        "house inside mill sail disc at {x},{z}"
                    );
                }
            }
        }
        if let Some(mine) = oak.scenes.iter().find(|s| s.kind == SceneKind::Mine) {
            let mut adit = 0;
            let mut head = 0;
            let mut rail = 0;
            for z in mine.rect.min_z..=mine.rect.max_z {
                for x in mine.rect.min_x..=mine.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::MineAdit => adit += 1,
                        CellKind::MineHead => head += 1,
                        CellKind::MineRail => rail += 1,
                        _ => {}
                    }
                }
            }
            assert!(adit >= 8, "mine adit portal {adit}");
            assert!(head >= 24, "larger headframe {head}");
            assert!(rail >= 10, "adit cart track {rail}");
        }
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x - 40,
        );
        let harbour_plan = build_plan(7, origin, coast, PaletteKind::Oak);
        let mut ships = 0;
        let mut boats = 0;
        let mut quay = 0;
        for z in harbour_plan.occ.bounds.min_z..=harbour_plan.occ.bounds.max_z {
            for x in harbour_plan.occ.bounds.min_x..=harbour_plan.occ.bounds.max_x {
                match harbour_plan.occ.kind(x, z) {
                    CellKind::Ship => ships += 1,
                    CellKind::Boat => boats += 1,
                    CellKind::Quay | CellKind::Crane => quay += 1,
                    _ => {}
                }
            }
        }
        assert!(
            ships >= 9,
            "coastal seed should place a cog, ships={ships} boats={boats} quay={quay}"
        );
        assert!(boats >= 3, "fishing boats {boats}");
        assert!(quay >= 2, "stone quay/cranes {quay}");
    }

    #[test]
    fn round12_cog_market_frontier_and_clear_yards() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Frontier),
            "missing frontier town: {kinds:?}"
        );
        let stalls = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Stall)
            .count();
        assert!(stalls >= 10, "packed market stalls {stalls}");
        assert!(
            oak.lots
                .iter()
                .any(|lot| lot.kind == BuildingKind::TownHall),
            "clocktower hall facing the square"
        );
        let market = oak.market;
        let facing = |lot: &Lot| {
            matches!(
                lot.kind,
                BuildingKind::Timber | BuildingKind::Townhouse | BuildingKind::TownHall
            )
        };
        let north = oak
            .lots
            .iter()
            .filter(|lot| {
                facing(lot)
                    && lot.rect.min_z <= market.min_z + 6
                    && lot.rect.max_z >= market.min_z - 16
                    && lot.rect.max_z <= market.min_z + 8
                    && lot.rect.max_x >= market.min_x
                    && lot.rect.min_x <= market.max_x
            })
            .count();
        let south = oak
            .lots
            .iter()
            .filter(|lot| {
                facing(lot)
                    && lot.rect.max_z >= market.max_z - 6
                    && lot.rect.min_z <= market.max_z + 16
                    && lot.rect.min_z >= market.max_z - 8
                    && lot.rect.max_x >= market.min_x
                    && lot.rect.min_x <= market.max_x
            })
            .count();
        let west = oak
            .lots
            .iter()
            .filter(|lot| {
                facing(lot)
                    && lot.rect.min_x <= market.min_x + 6
                    && lot.rect.max_x >= market.min_x - 16
                    && lot.rect.max_x <= market.min_x + 8
                    && lot.rect.max_z >= market.min_z
                    && lot.rect.min_z <= market.max_z
            })
            .count();
        let east = oak
            .lots
            .iter()
            .filter(|lot| {
                facing(lot)
                    && lot.rect.max_x >= market.max_x - 6
                    && lot.rect.min_x <= market.max_x + 16
                    && lot.rect.min_x >= market.max_x - 8
                    && lot.rect.max_z >= market.min_z
                    && lot.rect.min_z <= market.max_z
            })
            .count();
        assert!(north >= 1, "market north frontage {north}");
        assert!(south >= 1, "market south frontage {south}");
        assert!(west >= 1, "market west frontage {west}");
        assert!(east >= 1, "market east frontage {east}");
        if let Some(front) = oak.scenes.iter().find(|s| s.kind == SceneKind::Frontier) {
            let mut burnt = 0;
            let mut treb = 0;
            let mut wall = 0;
            for z in front.rect.min_z..=front.rect.max_z {
                for x in front.rect.min_x..=front.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::Burnt => burnt += 1,
                        CellKind::SiegeTreb => treb += 1,
                        CellKind::TownWall | CellKind::TownTower | CellKind::Ruin => wall += 1,
                        CellKind::SiegeTrench => wall += 1,
                        _ => {}
                    }
                }
            }
            assert!(burnt >= 20, "burned houses {burnt}");
            assert!(treb >= 8, "trebuchet pits {treb}");
            assert!(wall >= 20, "damaged walls {wall}");
        }
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x - 40,
        );
        let harbour_plan = build_plan(7, origin, coast, PaletteKind::Oak);
        let mut ships = 0;
        let mut boats = 0;
        let mut quay = 0;
        let mut crane = 0;
        let mut hull: Option<Rect> = None;
        for z in harbour_plan.occ.bounds.min_z..=harbour_plan.occ.bounds.max_z {
            for x in harbour_plan.occ.bounds.min_x..=harbour_plan.occ.bounds.max_x {
                match harbour_plan.occ.kind(x, z) {
                    CellKind::Ship => {
                        ships += 1;
                        hull = Some(hull.map_or_else(
                            || Rect::new(x, z, x, z),
                            |rect| {
                                Rect::new(
                                    rect.min_x.min(x),
                                    rect.min_z.min(z),
                                    rect.max_x.max(x),
                                    rect.max_z.max(z),
                                )
                            },
                        ));
                    }
                    CellKind::Boat => boats += 1,
                    CellKind::Quay => quay += 1,
                    CellKind::Crane => crane += 1,
                    _ => {}
                }
            }
        }
        assert!(
            ships >= 40,
            "cog hull should be 15 long, ships={ships} boats={boats}"
        );
        let hull = hull.expect("harbour cog");
        assert!(
            hull.width().max(hull.depth()) >= COG_LEN,
            "cog keel {}x{}",
            hull.width(),
            hull.depth()
        );
        assert!(boats >= 9, "2–3 fishing boats {boats}");
        assert!(quay >= 2, "stone quay {quay}");
        assert!(crane >= 1, "harbour crane {crane}");
        assert!(
            harbour_plan
                .scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::Harbour),
            "harbour scene missing"
        );
    }

    #[test]
    fn cathedral_terraces_on_world_seeds() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::sync::Arc;

        for seed in [42u64, 314_159, 20_261_025] {
            let boxed = get_world_gen(
                Seed(seed),
                Dimension::OVERWORLD,
                false,
                Vec::new(),
                String::new(),
            );
            let world_gen = Arc::from(boxed);
            crate::height::register_world_gen(Arc::clone(&world_gen));
            let plan = crate::plan::plan_for(seed, 0, 0, &world_gen);
            let has_cat = plan
                .scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::Cathedral);
            if !has_cat {
                let town = plan.town;
                let inner = town.deflate(3);
                let keep = plan.castle.bounds.inflate(2);
                let mut keep_hits = 0;
                let mut dry_hits = 0;
                let mut ok = 0;
                let mut scanned = 0;
                let (w, d) = (30, 24);
                if inner.width() >= w && inner.depth() >= d {
                    let mut z = inner.min_z;
                    while z + d <= inner.max_z {
                        let mut x = inner.min_x;
                        while x + w <= inner.max_x {
                            scanned += 1;
                            let rect = Rect::new(x, z, x + w - 1, z + d - 1);
                            x += 8;
                            if keep.intersects(rect) {
                                keep_hits += 1;
                                continue;
                            }
                            let dry = plan
                                .heights
                                .dry_ratio(rect.min_x, rect.min_z, rect.max_x, rect.max_z);
                            if dry < 50 {
                                dry_hits += 1;
                                continue;
                            }
                            ok += 1;
                        }
                        z += 8;
                    }
                }
                panic!(
                    "seed {seed} should get a cathedral, town={}x{} {town:?} inner={}x{} castle={:?} dry_town={} scanned={scanned} keep={keep_hits} wet={dry_hits} ok={ok} scenes={:?}",
                    town.width(),
                    town.depth(),
                    inner.width(),
                    inner.depth(),
                    plan.castle.bounds,
                    plan.heights
                        .dry_ratio(town.min_x, town.min_z, town.max_x, town.max_z),
                    plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
                );
            }
            for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
                for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                    if plan.occ.kind(x, z) != CellKind::Ship {
                        continue;
                    }
                    assert!(
                        water_body_ok(&plan.heights, plan.bounds, x, z),
                        "seed {seed} ship on a small pool at {x},{z}"
                    );
                }
            }
        }
    }

    #[test]
    fn round13_rose_harbour_lake_frontier_and_riverside() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Monastery),
            "hilltop monastery: {kinds:?}"
        );
        if let Some(abbey) = oak.scenes.iter().find(|s| s.kind == SceneKind::Monastery) {
            let (ax, az) = abbey.rect.center();
            let mut road = 0;
            for z in az - 40..=az + 40 {
                for x in ax - 40..=ax + 40 {
                    if matches!(
                        oak.occ.kind(x, z),
                        CellKind::Road
                            | CellKind::RoadStairN
                            | CellKind::RoadStairS
                            | CellKind::RoadStairE
                            | CellKind::RoadStairW
                    ) {
                        road += 1;
                    }
                }
            }
            assert!(road >= 8, "monastery switchback {road}");
        }
        if let Some(front) = oak.scenes.iter().find(|s| s.kind == SceneKind::Frontier) {
            let mut stone = 0;
            let mut trench = 0;
            for z in front.rect.min_z..=front.rect.max_z {
                for x in front.rect.min_x..=front.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::TownWall | CellKind::TownTower => stone += 1,
                        CellKind::SiegeTrench => trench += 1,
                        _ => {}
                    }
                }
            }
            assert!(stone >= 20, "frontier stone curtain {stone}");
            assert!(trench >= 8, "siege trenches {trench}");
        }
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x - 40,
        );
        let harbour_plan = build_plan(7, origin, coast, PaletteKind::Oak);
        let mut breakwater = 0;
        let mut quay = 0;
        for z in harbour_plan.occ.bounds.min_z..=harbour_plan.occ.bounds.max_z {
            for x in harbour_plan.occ.bounds.min_x..=harbour_plan.occ.bounds.max_x {
                match harbour_plan.occ.kind(x, z) {
                    CellKind::Breakwater => breakwater += 1,
                    CellKind::Quay | CellKind::Crane => quay += 1,
                    _ => {}
                }
            }
        }
        assert!(breakwater >= 8, "harbour breakwater {breakwater}");
        assert!(quay >= 8, "bigger quay {quay}");
        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let kinds: Vec<_> = river_plan.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Riverside),
            "riverside town: {kinds:?}"
        );
        if let Some(scene) = river_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Riverside)
        {
            let mut bridge = 0;
            let mut docks = 0;
            for z in scene.rect.min_z..=scene.rect.max_z {
                for x in scene.rect.min_x..=scene.rect.max_x {
                    match river_plan.occ.kind(x, z) {
                        CellKind::Bridge => bridge += 1,
                        CellKind::Dock => docks += 1,
                        _ => {}
                    }
                }
            }
            assert!(bridge >= 8, "stone bridge {bridge}");
            assert!(docks >= 2, "riverside docks {docks}");
            let mills = river_plan
                .lots
                .iter()
                .filter(|lot| {
                    lot.kind == BuildingKind::Watermill && scene.rect.intersects(lot.rect)
                })
                .count();
            let mut wheels = 0;
            let mut race = 0;
            for z in scene.rect.min_z..=scene.rect.max_z {
                for x in scene.rect.min_x..=scene.rect.max_x {
                    match river_plan.occ.kind(x, z) {
                        CellKind::WaterWheel => wheels += 1,
                        CellKind::MillRace | CellKind::Sluice => race += 1,
                        _ => {}
                    }
                }
            }
            assert!(mills >= 1, "riverside watermills {mills}");
            assert!(wheels >= 3, "water wheels {wheels}");
            assert!(race >= 2, "mill race/sluice {race}");
        }
    }

    #[test]
    fn round14_harbour_showcase_has_cog_quay_and_breakwater() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::sync::Arc;

        // World scan: seed 1 cell -4,5 has a real lake/coast berth with a cog,
        // quay, crane and breakwater. Nearby hits (seed 2 cell 0,4 and desert
        // 314159 cell -4,5) miss the cog or the breakwater.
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
        assert!(
            plan.scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::Harbour),
            "showcase seed 1 cell -4,5 should be a harbour town, scenes={:?}",
            plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
        );
        let mut ship = 0;
        let mut boat = 0;
        let mut quay = 0;
        let mut crane = 0;
        let mut breakwater = 0;
        let mut lighthouse = 0;
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Ship => ship += 1,
                    CellKind::Boat => boat += 1,
                    CellKind::Quay => quay += 1,
                    CellKind::Crane => crane += 1,
                    CellKind::Breakwater => breakwater += 1,
                    CellKind::Lighthouse => lighthouse += 1,
                    _ => {}
                }
            }
        }
        assert!(
            ship >= 9,
            "harbour cog hulls {ship} boats={boat} quay={quay} crane={crane} scenes={:?}",
            plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
        );
        assert!(boat >= 8, "second harbour boat {boat}");
        assert!(quay >= 8, "harbour quay {quay}");
        assert!(crane >= 1, "harbour crane {crane}");
        assert!(breakwater >= 8, "harbour breakwater {breakwater}");
        assert!(lighthouse >= 1, "lighthouse on the breakwater {lighthouse}");
        for mill in plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Watermill)
        {
            for z in mill.rect.min_z..=mill.rect.max_z {
                for x in mill.rect.min_x..=mill.rect.max_x {
                    assert_eq!(
                        plan.occ.kind(x, z),
                        CellKind::Building,
                        "watermill {} envelope at {x},{z} is {:?}",
                        mill.id,
                        plan.occ.kind(x, z)
                    );
                }
            }
        }
        let overview = crate::render::overview_bounds(&plan);
        assert!(
            overview.intersects(plan.town),
            "harbour aerial should include the town"
        );
    }

    #[test]
    fn round14_manor_switchback_and_rose_oculus() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Manor),
            "hill-fort manor: {kinds:?}"
        );
        if let Some(manor) = oak.scenes.iter().find(|s| s.kind == SceneKind::Manor) {
            let mut wall = 0;
            let mut gate = 0;
            for z in manor.rect.min_z..=manor.rect.max_z {
                for x in manor.rect.min_x..=manor.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::Palisade
                        | CellKind::FortressWall
                        | CellKind::FortressTower => wall += 1,
                        CellKind::TownGate | CellKind::PalisadeGate => gate += 1,
                        _ => {}
                    }
                }
            }
            assert!(wall >= 40, "manor curtain {wall}");
            assert!(gate >= 3, "manor gatehouse {gate}");
            let hall = oak
                .lots
                .iter()
                .filter(|lot| lot.kind == BuildingKind::TownHall && manor.rect.intersects(lot.rect))
                .count();
            assert!(hall >= 1, "manor hall {hall}");
        }
        if let Some(abbey) = oak.scenes.iter().find(|s| s.kind == SceneKind::Monastery) {
            let (ax, az) = abbey.rect.center();
            let mut road = 0;
            let mut retain = 0;
            let mut stairs = 0;
            for z in az - 50..=az + 50 {
                for x in ax - 50..=ax + 50 {
                    match oak.occ.kind(x, z) {
                        CellKind::Road => road += 1,
                        CellKind::Retaining => retain += 1,
                        CellKind::RoadStairN
                        | CellKind::RoadStairS
                        | CellKind::RoadStairE
                        | CellKind::RoadStairW => {
                            stairs += 1;
                            road += 1;
                        }
                        _ => {}
                    }
                }
            }
            assert!(road >= 16, "switchback path {road}");
            assert!(retain >= 8, "switchback retaining {retain}");
            assert!(stairs >= 4, "switchback stairs {stairs}");
        }
    }

    #[test]
    fn round15_vineyard_wheel_and_harbour_richness() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::Vineyard),
            "abbey vineyard: {kinds:?}"
        );
        if let Some(yard) = oak.scenes.iter().find(|s| s.kind == SceneKind::Vineyard) {
            let mut wall = 0;
            let mut vines = 0;
            let mut arcade = 0;
            for z in yard.rect.min_z..=yard.rect.max_z {
                for x in yard.rect.min_x..=yard.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::TownWall | CellKind::TownTower => wall += 1,
                        CellKind::Vine => vines += 1,
                        CellKind::Arcade => arcade += 1,
                        _ => {}
                    }
                }
            }
            assert!(wall >= 40, "vineyard curtain {wall}");
            assert!(vines >= 20, "terraced vines {vines}");
            assert!(arcade >= 8, "vineyard cloister {arcade}");
            let press = oak
                .lots
                .iter()
                .filter(|lot| lot.kind == BuildingKind::Winepress && yard.rect.intersects(lot.rect))
                .count();
            assert!(press >= 1, "winepress house {press}");
            let cottages = oak
                .lots
                .iter()
                .filter(|lot| lot.kind == BuildingKind::Cottage && yard.rect.intersects(lot.rect))
                .count();
            assert!(cottages >= 2, "vineyard village cottages {cottages}");
        }
        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let mut wheels = 0;
        for z in river_plan.occ.bounds.min_z..=river_plan.occ.bounds.max_z {
            for x in river_plan.occ.bounds.min_x..=river_plan.occ.bounds.max_x {
                if river_plan.occ.kind(x, z) == CellKind::WaterWheel {
                    wheels += 1;
                }
            }
        }
        assert!(wheels >= 5, "standing mill wheel columns {wheels}");
        let mills = river_plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Watermill)
            .count();
        assert!(mills >= 1, "riverside watermills {mills}");
    }

    #[test]
    fn round16_outer_vines_lighthouse_tip_and_ship_contrast() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let yard = oak
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Vineyard)
            .expect("abbey vineyard");
        let mut wall_min_x = i32::MAX;
        let mut wall_max_x = i32::MIN;
        let mut wall_min_z = i32::MAX;
        let mut wall_max_z = i32::MIN;
        let mut retaining = 0;
        for z in yard.rect.min_z..=yard.rect.max_z {
            for x in yard.rect.min_x..=yard.rect.max_x {
                match oak.occ.kind(x, z) {
                    CellKind::TownWall | CellKind::TownTower => {
                        wall_min_x = wall_min_x.min(x);
                        wall_max_x = wall_max_x.max(x);
                        wall_min_z = wall_min_z.min(z);
                        wall_max_z = wall_max_z.max(z);
                    }
                    CellKind::Retaining => retaining += 1,
                    _ => {}
                }
            }
        }
        let mut outer_vines = 0;
        for z in yard.rect.min_z..=yard.rect.max_z {
            for x in yard.rect.min_x..=yard.rect.max_x {
                if oak.occ.kind(x, z) != CellKind::Vine {
                    continue;
                }
                if x < wall_min_x || x > wall_max_x || z < wall_min_z || z > wall_max_z {
                    outer_vines += 1;
                }
            }
        }
        assert!(retaining >= 8, "vineyard retaining terraces {retaining}");
        assert!(
            outer_vines >= 16,
            "vine rows should sit outside the cloister wall, outer={outer_vines} wall=({wall_min_x}..{wall_max_x},{wall_min_z}..{wall_max_z})"
        );

        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x - 40,
        );
        let harbour = build_plan(7, origin, coast, PaletteKind::Oak);
        let mut ship_cells = Vec::new();
        let mut light_cells = Vec::new();
        for z in harbour.occ.bounds.min_z..=harbour.occ.bounds.max_z {
            for x in harbour.occ.bounds.min_x..=harbour.occ.bounds.max_x {
                match harbour.occ.kind(x, z) {
                    CellKind::Ship => ship_cells.push((x, z)),
                    CellKind::Lighthouse => light_cells.push((x, z)),
                    _ => {}
                }
            }
        }
        assert!(
            light_cells.len() >= 8,
            "octagonal lighthouse {}",
            light_cells.len()
        );
        let adjacent = light_cells.iter().any(|&(lx, lz)| {
            ship_cells
                .iter()
                .any(|&(sx, sz)| (lx - sx).abs() <= 1 && (lz - sz).abs() <= 1)
        });
        assert!(!adjacent, "lighthouse should not sit against the cog");

        let volume = crate::stamp::fill_volume(&harbour);
        let mut dark_oak = 0;
        let mut spruce = 0;
        let mut white_wool = 0;
        let mut banner = 0;
        for &(x, z) in &ship_cells {
            let ground = harbour.heights.height(x, z);
            let sea = harbour.heights.sea_level;
            for y in sea - 3..=sea.max(ground) + 20 {
                let Some(state) = volume.get(x, y, z) else {
                    continue;
                };
                let id = pumpkin_data::Block::from_state_id(state.id).id;
                if id == pumpkin_data::Block::DARK_OAK_PLANKS.id
                    || id == pumpkin_data::Block::DARK_OAK_LOG.id
                {
                    dark_oak += 1;
                }
                if id == pumpkin_data::Block::SPRUCE_SLAB.id
                    || id == pumpkin_data::Block::SPRUCE_PLANKS.id
                    || id == pumpkin_data::Block::SPRUCE_LOG.id
                {
                    spruce += 1;
                }
                if id == pumpkin_data::Block::WHITE_WOOL.id {
                    white_wool += 1;
                }
                if id == pumpkin_data::Block::WHITE_BANNER.id {
                    banner += 1;
                }
            }
        }
        assert!(dark_oak >= 12, "dark-oak cog hull {dark_oak}");
        assert!(spruce >= 6, "spruce cog deck {spruce}");
        assert!(white_wool >= 4, "white wool sail {white_wool}");
        assert!(banner >= 1, "sail banner {banner}");
    }

    #[test]
    fn round17_wheel_outskirts_castle_spires_and_gorge() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let (w, d) = oak.castle.footprint();
        assert!(w >= 128 && d >= 128, "castle {w}x{d} below 128×128");
        assert!(
            oak.castle
                .keep_masses
                .iter()
                .any(|mass| matches!(mass.spec.roof, crate::castle::RoofKind::Spire))
                || oak
                    .castle
                    .tower_specs
                    .iter()
                    .any(|spec| matches!(spec.roof, crate::castle::RoofKind::Spire)),
            "castle skyline should include a spire"
        );
        let mixed_roofs = oak
            .castle
            .tower_specs
            .iter()
            .any(|spec| !matches!(spec.roof, crate::castle::RoofKind::Spire))
            && oak.castle.tower_specs.iter().any(|spec| {
                matches!(
                    spec.roof,
                    crate::castle::RoofKind::Crenellated | crate::castle::RoofKind::Cone
                )
            });
        assert!(mixed_roofs, "towers should mix roof kinds");
        let mut hedges = 0;
        let mut walls = 0;
        let mut shrines = 0;
        let mut roadside = 0;
        for z in oak.occ.bounds.min_z..=oak.occ.bounds.max_z {
            for x in oak.occ.bounds.min_x..=oak.occ.bounds.max_x {
                match oak.occ.kind(x, z) {
                    CellKind::Hedge => hedges += 1,
                    CellKind::FieldWall => walls += 1,
                    CellKind::Shrine => shrines += 1,
                    kind if is_road_cell(kind)
                        && Dir::ALL.iter().any(|dir| {
                            matches!(
                                oak.occ.kind(x + dir.dx() * 2, z + dir.dz() * 2),
                                CellKind::Hedge | CellKind::FieldWall | CellKind::Farm
                            )
                        }) =>
                    {
                        roadside += 1;
                    }
                    _ => {}
                }
            }
        }
        assert!(hedges >= 20, "roadside hedgerows {hedges}");
        assert!(walls >= 12, "field walls {walls}");
        assert!(shrines >= 1, "wayside shrines {shrines}");
        assert!(roadside >= 8, "lived-in road edges {roadside}");
        let inns = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Tavern)
            .count();
        assert!(inns >= 1, "roadside inn or town tavern {inns}");

        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let mill = river_plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Watermill)
            .expect("riverside watermill");
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_z = i32::MAX;
        let mut max_z = i32::MIN;
        let mut wheels = 0;
        let mut bridges = 0;
        for z in river_plan.occ.bounds.min_z..=river_plan.occ.bounds.max_z {
            for x in river_plan.occ.bounds.min_x..=river_plan.occ.bounds.max_x {
                match river_plan.occ.kind(x, z) {
                    CellKind::WaterWheel => {
                        wheels += 1;
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_z = min_z.min(z);
                        max_z = max_z.max(z);
                    }
                    CellKind::Bridge => bridges += 1,
                    _ => {}
                }
            }
        }
        assert!(wheels >= 9, "wheel columns {wheels}");
        let across = if matches!(mill.facing, Dir::East | Dir::West) {
            max_z - min_z + 1
        } else {
            max_x - min_x + 1
        };
        let stand_out = if matches!(mill.facing, Dir::East | Dir::West) {
            max_x - min_x + 1
        } else {
            max_z - min_z + 1
        };
        assert!(across >= 9, "wheel across {across}");
        assert!(stand_out >= 3, "wheel stand-out {stand_out}");
        assert!(bridges >= 8, "roads should bridge water {bridges}");

        let gorge = HeightGrid::synthetic_gorge(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            origin.z + 80,
        );
        let gorge_plan = build_plan(13, origin, gorge, PaletteKind::Oak);
        let kinds: Vec<_> = gorge_plan.scenes.iter().map(|s| s.kind).collect();
        assert!(kinds.contains(&SceneKind::Gorge), "gorge town: {kinds:?}");
        let yard = gorge_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Gorge)
            .expect("gorge scene")
            .rect;
        let mut retaining = 0;
        let mut stairs = 0;
        let mut gates = 0;
        let mut towers = 0;
        let mut bridge = 0;
        for z in yard.min_z..=yard.max_z {
            for x in yard.min_x..=yard.max_x {
                match gorge_plan.occ.kind(x, z) {
                    CellKind::Retaining => retaining += 1,
                    CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW => stairs += 1,
                    CellKind::TownGate => gates += 1,
                    CellKind::TownTower => towers += 1,
                    CellKind::Bridge => bridge += 1,
                    _ => {}
                }
            }
        }
        assert!(retaining >= 12, "gorge terraces {retaining}");
        assert!(stairs >= 4, "gorge stairs {stairs}");
        assert!(gates >= 1, "fortified bridge gate {gates}");
        assert!(towers >= 4, "bridge-gate towers {towers}");
        let mut kinds_dbg = std::collections::BTreeMap::new();
        for z in yard.min_z..=yard.max_z {
            for x in yard.min_x..=yard.max_x {
                *kinds_dbg
                    .entry(format!("{:?}", gorge_plan.occ.kind(x, z)))
                    .or_insert(0) += 1;
            }
        }
        assert!(bridge >= 4, "gorge bridge {bridge} cells={kinds_dbg:?}");
        let houses = gorge_plan
            .lots
            .iter()
            .filter(|lot| {
                yard.intersects(lot.rect)
                    && matches!(lot.kind, BuildingKind::Cottage | BuildingKind::Townhouse)
            })
            .count();
        assert!(houses >= 3, "stacked gorge houses {houses}");
        let mut harbor = 0;
        let mut eaves = 0;
        for z in yard.min_z..=yard.max_z {
            for x in yard.min_x..=yard.max_x {
                match gorge_plan.occ.kind(x, z) {
                    CellKind::Harbor => harbor += 1,
                    CellKind::Eave => eaves += 1,
                    _ => {}
                }
            }
        }
        assert!(harbor >= 12, "gorge ravine {harbor}");
        assert!(eaves >= 4, "jettied gorge eaves {eaves}");
    }

    #[test]
    fn round18_fields_pastures_copses_bridges_and_island() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let mut pasture = 0;
        let mut orchard = 0;
        let mut farm = 0;
        for z in oak.occ.bounds.min_z..=oak.occ.bounds.max_z {
            for x in oak.occ.bounds.min_x..=oak.occ.bounds.max_x {
                match oak.occ.kind(x, z) {
                    CellKind::Pasture => pasture += 1,
                    CellKind::Orchard => orchard += 1,
                    CellKind::Farm => farm += 1,
                    _ => {}
                }
            }
        }
        assert!(pasture >= 20, "fenced pastures {pasture}");
        assert!(orchard >= 16, "woodland copses {orchard}");
        assert!(farm >= 40, "hinterland fields {farm}");

        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let mut wide = 0;
        let mut bridge = 0;
        for z in river_plan.occ.bounds.min_z..=river_plan.occ.bounds.max_z {
            for x in river_plan.occ.bounds.min_x..=river_plan.occ.bounds.max_x {
                if river_plan.occ.kind(x, z) != CellKind::Bridge {
                    continue;
                }
                bridge += 1;
                let along_x = river_plan.occ.kind(x - 1, z) == CellKind::Bridge
                    || river_plan.occ.kind(x + 1, z) == CellKind::Bridge;
                let width = if along_x {
                    i32::from(river_plan.occ.kind(x, z - 1) == CellKind::Bridge)
                        + i32::from(river_plan.occ.kind(x, z + 1) == CellKind::Bridge)
                } else {
                    i32::from(river_plan.occ.kind(x - 1, z) == CellKind::Bridge)
                        + i32::from(river_plan.occ.kind(x + 1, z) == CellKind::Bridge)
                };
                if width >= 2 {
                    wide += 1;
                }
            }
        }
        assert!(bridge >= 8, "river bridges {bridge}");
        assert!(wide >= 8, "bridges should be 3+ wide {wide}/{bridge}");

        let mut coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            50,
            origin.x - 40,
        );
        let island_x = origin.x - 120;
        let island_z = origin.z;
        for z in island_z - 16..=island_z + 16 {
            for x in island_x - 16..=island_x + 16 {
                let ix = (x - coast.min_x).div_euclid(coast.step);
                let iz = (z - coast.min_z).div_euclid(coast.step);
                if ix >= 0 && iz >= 0 && ix < coast.nx && iz < coast.nz {
                    let i = (iz * coast.nx + ix) as usize;
                    coast.heights[i] = 70;
                }
            }
        }
        let coast_plan = build_plan(1, origin, coast, PaletteKind::Oak);
        let island = coast_plan.scenes.iter().any(|scene| {
            scene.kind == SceneKind::Hamlet && scene.rect.max_x < coast_plan.town.min_x
        });
        let walled_west = coast_plan.scenes.iter().any(|scene| {
            if scene.rect.max_x >= coast_plan.town.min_x {
                return false;
            }
            let mut wall = 0;
            for z in scene.rect.min_z..=scene.rect.max_z {
                for x in scene.rect.min_x..=scene.rect.max_x {
                    if matches!(
                        coast_plan.occ.kind(x, z),
                        CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                    ) {
                        wall += 1;
                    }
                }
            }
            wall >= 20
        });
        assert!(
            island || walled_west,
            "west island village should wall a dry patch west of town"
        );
    }

    #[test]
    #[ignore = "one-off harbour cell scan"]
    fn scan_harbour_showcase_cells() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::sync::Arc;

        let seeds = [
            20_261_025u64,
            7,
            11,
            19,
            42,
            101,
            256,
            1_337,
            2_026,
            9_999,
            314_159,
            1,
            2,
            8,
            16,
            32,
            64,
            128,
        ];
        let mut hits = Vec::new();
        let mut best = (0usize, 0u64, 0i32, 0i32);
        for seed in seeds {
            let boxed = get_world_gen(
                Seed(seed),
                Dimension::OVERWORLD,
                false,
                Vec::new(),
                String::new(),
            );
            let world_gen = Arc::from(boxed);
            crate::height::register_world_gen(Arc::clone(&world_gen));
            for cx in -5..=5 {
                for cz in -5..=5 {
                    let origin = town_in_cell(seed, cx, cz);
                    let probe = HeightGrid::sample(
                        &world_gen,
                        origin.x - 200,
                        origin.z - 200,
                        origin.x + 200,
                        origin.z + 200,
                        40,
                    );
                    let sea = probe.sea_level;
                    let deep = probe.heights.iter().filter(|h| **h <= sea - 3).count();
                    let wet = probe.heights.iter().filter(|h| **h <= sea + 1).count();
                    if deep > best.0 {
                        best = (deep, seed, cx, cz);
                    }
                    if deep < 6 || wet < 10 {
                        continue;
                    }
                    let search = Rect::new(
                        origin.x - 200,
                        origin.z - 200,
                        origin.x + 200,
                        origin.z + 200,
                    );
                    let mut body = false;
                    'find: for z in (search.min_z..=search.max_z).step_by(40) {
                        for x in (search.min_x..=search.max_x).step_by(40) {
                            if super::water_body_ok(&probe, search, x, z) {
                                body = true;
                                break 'find;
                            }
                        }
                    }
                    if !body {
                        continue;
                    }
                    let plan = crate::plan::plan_for(seed, cx, cz, &world_gen);
                    if plan
                        .scenes
                        .iter()
                        .any(|scene| scene.kind == SceneKind::Harbour)
                    {
                        hits.push(format!("seed={seed} cell={cx},{cz} wet={wet} deep={deep}"));
                    }
                }
            }
        }
        assert!(
            !hits.is_empty(),
            "no harbour cell in the scanned set; best deep={} at seed={} cell={},{}",
            best.0,
            best.1,
            best.2,
            best.3
        );
        panic!("HARBOUR {}", hits.join(" | "));
    }

    #[test]
    fn round19_biome_landmarks() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let spruce = build_plan(7, origin, grid.clone(), PaletteKind::Spruce);
        let spruce_kinds: Vec<_> = spruce.scenes.iter().map(|s| s.kind).collect();
        assert!(
            spruce_kinds.contains(&SceneKind::StaveChurch),
            "taiga stave church: {spruce_kinds:?}"
        );
        assert!(
            spruce
                .lots
                .iter()
                .any(|lot| lot.kind == BuildingKind::StaveChurch),
            "stave church lot missing"
        );
        if let Some(lot) = spruce
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::StaveChurch)
        {
            let pad = lot.rect.inflate(8);
            let gothic = (pad.min_z..=pad.max_z).any(|z| {
                (pad.min_x..=pad.max_x).any(|x| {
                    matches!(
                        spruce.occ.kind(x, z),
                        CellKind::CathedralNave
                            | CellKind::CathedralTransept
                            | CellKind::CathedralChoir
                            | CellKind::CathedralTower
                    )
                })
            });
            assert!(!gothic, "stave church clipped into a cathedral");
        }

        let desert = build_plan(314_159, origin, grid.clone(), PaletteKind::Sandstone);
        let desert_kinds: Vec<_> = desert.scenes.iter().map(|s| s.kind).collect();
        assert!(
            desert_kinds.contains(&SceneKind::Caravanserai),
            "desert caravanserai: {desert_kinds:?}"
        );
        if let Some(yard) = desert
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Caravanserai)
        {
            let mut towers = 0;
            let mut plaza = 0;
            let mut arcade = 0;
            for z in yard.rect.min_z..=yard.rect.max_z {
                for x in yard.rect.min_x..=yard.rect.max_x {
                    match desert.occ.kind(x, z) {
                        CellKind::TownTower => towers += 1,
                        CellKind::Plaza => plaza += 1,
                        CellKind::Arcade => arcade += 1,
                        _ => {}
                    }
                }
            }
            assert!(towers >= 16, "caravanserai minarets {towers}");
            assert!(plaza >= 12, "caravanserai courtyard {plaza}");
            assert!(arcade >= 20, "caravanserai arcade {arcade}");
        }

        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(
            oak.scenes.iter().any(|s| s.kind == SceneKind::Vineyard),
            "hillside vineyard village"
        );
    }

    #[test]
    fn round20_street_infill_and_keep_forecourt() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let houses = oak
            .lots
            .iter()
            .filter(|lot| {
                matches!(
                    lot.kind,
                    BuildingKind::Cottage
                        | BuildingKind::Timber
                        | BuildingKind::Townhouse
                        | BuildingKind::Tavern
                        | BuildingKind::Blacksmith
                )
            })
            .count();
        assert!(houses >= 18, "street infill houses {houses}");
        let roadside = oak
            .lots
            .iter()
            .filter(|lot| {
                matches!(
                    lot.kind,
                    BuildingKind::Cottage | BuildingKind::Tavern | BuildingKind::Blacksmith
                ) && Dir::ALL.iter().any(|dir| {
                    let (cx, cz) = lot.rect.center();
                    (1..=10).any(|dist| {
                        is_road_cell(oak.occ.kind(cx + dir.dx() * dist, cz + dir.dz() * dist))
                    })
                })
            })
            .count();
        assert!(roadside >= 8, "lots facing a street {roadside}");
        let (kx, kz) = oak.castle.keep.center();
        let (hx, hz) = oak.castle.hall.center();
        let mut court = 0;
        let search = oak.castle.inner.inflate(8);
        for z in search.min_z..=search.max_z {
            for x in search.min_x..=search.max_x {
                if oak.occ.kind(x, z) != CellKind::CastleCourt {
                    continue;
                }
                if oak.castle.keep_mass_at(x, z).is_some() {
                    continue;
                }
                let near_keep = (x - kx).abs().max((z - kz).abs()) <= 18;
                let near_hall = (x - hx).abs().max((z - hz).abs()) <= 18;
                if near_keep && near_hall {
                    court += 1;
                }
            }
        }
        assert!(court >= 8, "keep-hall flag court pad {court}");
    }

    #[test]
    fn round21_capital_has_two_rings_districts_and_countryside() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(oak.capital);
        assert!(
            oak.town.width() >= 140 && oak.town.depth() >= 130,
            "capital lower city {}x{}",
            oak.town.width(),
            oak.town.depth()
        );
        assert!(
            oak.town_wall.len() >= 8,
            "inner+outer wall verts {}",
            oak.town_wall.len()
        );
        assert!(
            oak.gates.len() >= 4,
            "outer, castle, inner, side gates {}",
            oak.gates.len()
        );
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::MarketQuarter),
            "missing market quarter: {kinds:?}"
        );
        assert!(
            kinds.contains(&SceneKind::CraftsmenRow),
            "missing craftsmen row: {kinds:?}"
        );
        assert!(
            kinds.contains(&SceneKind::NobleQuarter),
            "missing noble quarter: {kinds:?}"
        );
        assert!(
            kinds.contains(&SceneKind::DocksQuarter),
            "missing docks quarter: {kinds:?}"
        );
        assert!(
            kinds.contains(&SceneKind::LumberCamp),
            "missing lumber camp: {kinds:?}"
        );
        let orchards = kinds.iter().filter(|k| **k == SceneKind::Orchard).count();
        let pastures = kinds.iter().filter(|k| **k == SceneKind::Pasture).count();
        assert!(orchards >= 1, "orchards {orchards}");
        assert!(pastures >= 1, "pastures {pastures}");
        let mills = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Windmill)
            .count();
        assert!(mills >= 2, "ridge/edge mills {mills}");
        let inns = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Tavern)
            .count();
        assert!(inns >= 1, "roadside inn {inns}");
        let mut shrine_cells = 0;
        for z in oak.bounds.min_z..=oak.bounds.max_z {
            for x in oak.bounds.min_x..=oak.bounds.max_x {
                if oak.occ.kind(x, z) == CellKind::Shrine {
                    shrine_cells += 1;
                }
            }
        }
        assert!(shrine_cells >= 1, "wayside shrine {shrine_cells}");
        let (kx, kz) = oak.castle.keep.center();
        let (hx, hz) = oak.castle.hall.center();
        let mut court = 0;
        let search = oak.castle.inner.inflate(8);
        for z in search.min_z..=search.max_z {
            for x in search.min_x..=search.max_x {
                if oak.occ.kind(x, z) != CellKind::CastleCourt {
                    continue;
                }
                if oak.castle.keep_mass_at(x, z).is_some() {
                    continue;
                }
                let near_keep = (x - kx).abs().max((z - kz).abs()) <= 18;
                let near_hall = (x - hx).abs().max((z - hz).abs()) <= 18;
                if near_keep && near_hall {
                    court += 1;
                }
            }
        }
        assert!(court >= 8, "keep-hall flag court still clear {court}");
        let mut court_buildings = 0;
        for z in search.min_z..=search.max_z {
            for x in search.min_x..=search.max_x {
                if oak.occ.kind(x, z) == CellKind::CastleCourt {
                    let id = oak.occ.lot(x, z);
                    if id != 0 {
                        court_buildings += 1;
                    }
                }
            }
        }
        assert_eq!(court_buildings, 0, "lots overwrote keep court");
    }

    #[test]
    fn round21_harbour_is_not_a_two_ring_capital() {
        let origin = town_in_cell(1, -4, 5);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let plan = build_plan(1, origin, grid, PaletteKind::Oak);
        assert!(!plan.capital);
        assert!(
            plan.town_wall.len() <= 4,
            "non-capital should keep one ring {}",
            plan.town_wall.len()
        );
        assert!(
            !plan
                .scenes
                .iter()
                .any(|s| s.kind == SceneKind::MarketQuarter),
            "districts are capital-only"
        );
    }

    #[test]
    fn round22_city_curtain_dense_pack_and_cathedral_close() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(oak.capital);
        let wall = oak.town.inflate(2);
        let mut ring = 0;
        let mut walled = 0;
        let mut towers = 0;
        for z in wall.min_z - 6..=wall.max_z + 6 {
            for x in wall.min_x - 6..=wall.max_x + 6 {
                let dx = (x - wall.min_x).abs().min((x - wall.max_x).abs());
                let dz = (z - wall.min_z).abs().min((z - wall.max_z).abs());
                if dx > 6 && dz > 6 {
                    continue;
                }
                ring += 1;
                match oak.occ.kind(x, z) {
                    CellKind::TownWall | CellKind::TownGate => walled += 1,
                    CellKind::TownTower => {
                        walled += 1;
                        towers += 1;
                    }
                    _ => {}
                }
            }
        }
        assert!(
            walled * 100 / ring.max(1) >= 18,
            "outer curtain too gappy walled={walled} ring={ring}"
        );
        assert!(towers >= 40, "interval towers on the city curtain {towers}");
        let town_gates = oak
            .gates
            .iter()
            .filter(|g| g.kind == crate::info::GateKind::Town)
            .count();
        assert!(town_gates >= 3, "road gatehouses {town_gates}");
        let mut n = 0;
        let mut built = 0;
        for z in oak.town.min_z..=oak.town.max_z {
            for x in oak.town.min_x..=oak.town.max_x {
                n += 1;
                if !matches!(
                    oak.occ.kind(x, z),
                    CellKind::Empty
                        | CellKind::Green
                        | CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Pasture
                        | CellKind::Orchard
                ) {
                    built += 1;
                }
            }
        }
        let pct = built * 100 / n.max(1);
        assert!(pct >= 60, "built coverage inside lower wall {pct}%");
        let close = oak
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::CathedralClose);
        if let Some(close) = close {
            let mut grave = 0;
            let mut arcade = 0;
            let mut house = 0;
            for z in close.rect.min_z..=close.rect.max_z {
                for x in close.rect.min_x..=close.rect.max_x {
                    match oak.occ.kind(x, z) {
                        CellKind::Grave | CellKind::Lychgate => grave += 1,
                        CellKind::Arcade => arcade += 1,
                        CellKind::Building => house += 1,
                        _ => {}
                    }
                }
            }
            assert!(
                grave >= 8 || arcade >= 8,
                "cathedral close grave={grave} cloister={arcade}"
            );
            let _ = house;
        } else {
            let cat = oak
                .scenes
                .iter()
                .find(|s| s.kind == SceneKind::Cathedral)
                .map(|s| s.rect.inflate(18));
            if let Some(around) = cat {
                let mut grave = 0;
                let mut arcade = 0;
                for z in around.min_z..=around.max_z {
                    for x in around.min_x..=around.max_x {
                        match oak.occ.kind(x, z) {
                            CellKind::Grave | CellKind::Lychgate => grave += 1,
                            CellKind::Arcade => arcade += 1,
                            _ => {}
                        }
                    }
                }
                assert!(
                    grave >= 8 || arcade >= 8,
                    "cathedral precinct grave={grave} cloister={arcade}"
                );
            }
        }
        let mut court_buildings = 0;
        let search = oak.castle.inner.inflate(8);
        for z in search.min_z..=search.max_z {
            for x in search.min_x..=search.max_x {
                if oak.occ.kind(x, z) == CellKind::CastleCourt && oak.occ.lot(x, z) != 0 {
                    court_buildings += 1;
                }
            }
        }
        assert_eq!(court_buildings, 0, "lots overwrote keep court");
    }

    #[test]
    fn round23_curtain_ring_in_town_cathedral_and_suburb() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(oak.capital);
        let wall = oak.town.inflate(2);
        let mut plaza = 0;
        let mut ditch = 0;
        let mut towers = 0;
        let mut wall_w = 0;
        for z in oak.town.min_z..=oak.town.max_z {
            for x in oak.town.min_x..=oak.town.max_x {
                let d = (x - oak.town.min_x)
                    .min(oak.town.max_x - x)
                    .min(z - oak.town.min_z)
                    .min(oak.town.max_z - z);
                if d <= 2 && oak.occ.kind(x, z) == CellKind::Plaza {
                    plaza += 1;
                }
            }
        }
        for z in wall.min_z - 5..=wall.max_z + 5 {
            for x in wall.min_x - 5..=wall.max_x + 5 {
                match oak.occ.kind(x, z) {
                    CellKind::CityDitch => ditch += 1,
                    CellKind::TownTower => towers += 1,
                    CellKind::TownWall => wall_w += 1,
                    _ => {}
                }
            }
        }
        assert!(plaza >= 80, "pomerium plaza {plaza}");
        assert!(ditch >= 80, "city fosse {ditch}");
        assert!(wall_w >= 200, "3-wide curtain {wall_w}");
        assert!(towers >= 80, "round interval towers {towers}");
        let cat = oak
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Cathedral)
            .expect("cathedral");
        let (cx, cz) = cat.rect.center();
        assert!(
            oak.town.contains(cx, cz),
            "cathedral should sit inside the walls {:?}",
            cat.rect
        );
        let mut west = 0;
        let mut crossing = 0;
        let mut fly = 0;
        for z in cat.rect.min_z..=cat.rect.max_z {
            for x in cat.rect.min_x..=cat.rect.max_x {
                match oak.occ.kind(x, z) {
                    CellKind::CathedralTower if x <= cat.rect.min_x + 14 => west += 1,
                    CellKind::CathedralTower => crossing += 1,
                    CellKind::CathedralButtress => fly += 1,
                    _ => {}
                }
            }
        }
        assert!(west >= 48, "twin west towers {west}");
        assert!(crossing >= 20, "crossing tower {crossing}");
        assert!(fly >= 18, "flying buttresses {fly}");
        assert!(
            oak.scenes.iter().any(|s| s.kind == SceneKind::Extramural),
            "extramural suburb missing: {:?}",
            oak.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
        );
    }

    #[test]
    fn round24_fosse_and_lanes_strip_trees_and_get_street_life() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        assert!(oak.walled_city);
        let wall = oak.town.inflate(2);
        let mut ditch = 0;
        let mut plaza = 0;
        for z in wall.min_z - 5..=wall.max_z + 5 {
            for x in wall.min_x - 5..=wall.max_x + 5 {
                match oak.occ.kind(x, z) {
                    CellKind::CityDitch => {
                        ditch += 1;
                        assert!(
                            oak.strips_trees(x, z),
                            "fosse at {x},{z} should strip vanilla trees"
                        );
                    }
                    CellKind::Plaza if oak.town.contains(x, z) => {
                        plaza += 1;
                        assert!(oak.strips_trees(x, z), "pomerium at {x},{z}");
                    }
                    CellKind::TownWall | CellKind::TownTower => {
                        assert!(oak.strips_trees(x, z), "curtain at {x},{z}");
                    }
                    _ => {}
                }
            }
        }
        assert!(ditch >= 80, "city fosse {ditch}");
        assert!(plaza >= 80, "pomerium {plaza}");
        let stalls = oak
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Stall)
            .count();
        assert!(stalls >= 12, "street and market stalls {stalls}");
        let mut wells = 0;
        for z in oak.town.min_z..=oak.town.max_z {
            for x in oak.town.min_x..=oak.town.max_x {
                if oak.occ.kind(x, z) == CellKind::Well {
                    wells += 1;
                }
            }
        }
        assert!(wells >= 9, "well heads {wells}");
    }

    #[test]
    fn round24_coastal_megacity_gets_two_ring() {
        let origin = town_in_cell(1, -4, 5);
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x + 80,
        );
        let plan = build_plan(1, origin, coast, PaletteKind::Oak);
        assert!(!plan.capital);
        assert!(plan.walled_city, "coastal harbour should be a walled city");
        let mut ditch = 0;
        let mut towers = 0;
        let wall = plan.town.inflate(2);
        for z in wall.min_z - 5..=wall.max_z + 5 {
            for x in wall.min_x - 5..=wall.max_x + 5 {
                match plan.occ.kind(x, z) {
                    CellKind::CityDitch => ditch += 1,
                    CellKind::TownTower => towers += 1,
                    _ => {}
                }
            }
        }
        assert!(ditch >= 40, "harbour fosse/sea wall {ditch}");
        assert!(towers >= 40, "harbour round towers {towers}");
    }

    #[test]
    fn round24_taiga_and_desert_capitals_keep_two_ring() {
        let origin = town_in_cell(20_261_025, 0, 0);
        for palette in [PaletteKind::Spruce, PaletteKind::Sandstone] {
            let grid = HeightGrid::synthetic_slope(
                origin.x - 360,
                origin.z - 360,
                origin.x + 360,
                origin.z + 360,
                8,
                80,
                18,
                8,
            );
            let plan = build_plan(20_261_025, origin, grid, palette);
            assert!(
                plan.walled_city,
                "{palette:?} capital should be a walled city"
            );
            let mut ditch = 0;
            let mut towers = 0;
            let wall = plan.town.inflate(2);
            for z in wall.min_z - 5..=wall.max_z + 5 {
                for x in wall.min_x - 5..=wall.max_x + 5 {
                    match plan.occ.kind(x, z) {
                        CellKind::CityDitch => ditch += 1,
                        CellKind::TownTower => towers += 1,
                        _ => {}
                    }
                }
            }
            assert!(ditch >= 80, "{palette:?} fosse {ditch}");
            assert!(towers >= 40, "{palette:?} round towers {towers}");
        }
    }

    fn cathedral_counts(plan: &crate::plan::TownPlan) -> (i32, i32, i32, i32, i32) {
        let Some(cat) = plan.scenes.iter().find(|s| s.kind == SceneKind::Cathedral) else {
            return (0, 0, 0, 0, 0);
        };
        let mut nave = 0;
        let mut choir = 0;
        let mut tower = 0;
        let mut west = 0;
        let mut fly = 0;
        for z in cat.rect.min_z..=cat.rect.max_z {
            for x in cat.rect.min_x..=cat.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::CathedralNave => nave += 1,
                    CellKind::CathedralChoir => choir += 1,
                    CellKind::CathedralTower if x <= cat.rect.min_x + 14 => {
                        tower += 1;
                        west += 1;
                    }
                    CellKind::CathedralTower => tower += 1,
                    CellKind::CathedralButtress => fly += 1,
                    _ => {}
                }
            }
        }
        (nave, choir, tower, west, fly)
    }

    #[test]
    fn round25_desert_cathedral_is_basilica() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Sandstone);
        let (nave, choir, tower, _, fly) = cathedral_counts(&plan);
        assert!(nave >= 40, "basilica nave {nave}");
        assert!(choir >= 40, "gold-dome drum {choir}");
        assert!(
            (12..120).contains(&tower),
            "one minaret-style tower {tower}"
        );
        assert_eq!(fly, 0, "desert basilica has no flying buttresses");
    }

    #[test]
    fn round25_taiga_cathedral_is_romanesque() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Spruce);
        let (nave, choir, tower, _, fly) = cathedral_counts(&plan);
        assert!(nave >= 40, "romanesque nave {nave}");
        assert!(choir >= 8, "romanesque choir {choir}");
        assert!(tower >= 60, "round towers {tower}");
        assert_eq!(fly, 0, "romanesque church has no flying buttresses");
    }

    #[test]
    fn round25_gothic_tower_counts_vary_per_seed() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let classic = build_plan(20_261_025, origin, grid.clone(), PaletteKind::Oak);
        let other = build_plan(42, origin, grid, PaletteKind::Oak);
        let (_, _, tower_a, west_a, fly_a) = cathedral_counts(&classic);
        let (_, _, tower_b, west_b, fly_b) = cathedral_counts(&other);
        assert!(west_a >= 48, "classic twin west {west_a}");
        assert!(fly_a >= 18 && fly_b >= 18, "gothic keeps flyers");
        assert!(
            tower_a != tower_b || west_a != west_b,
            "gothic tower counts should vary classic={tower_a}/{west_a} other={tower_b}/{west_b}"
        );
    }

    #[test]
    fn round25_harbour_fish_market_and_fleet() {
        let origin = town_in_cell(1, -4, 5);
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x + 80,
        );
        let plan = build_plan(1, origin, coast, PaletteKind::Oak);
        let mut ship = 0;
        let mut boat = 0;
        let mut crane = 0;
        let mut quay = 0;
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Ship => ship += 1,
                    CellKind::Boat => boat += 1,
                    CellKind::Crane => crane += 1,
                    CellKind::Quay => quay += 1,
                    _ => {}
                }
            }
        }
        let all_stalls = plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Stall)
            .count();
        let stalls = plan
            .lots
            .iter()
            .filter(|lot| {
                lot.kind == BuildingKind::Stall
                    && (lot.rect.min_z.saturating_sub(6)..=lot.rect.max_z + 6).any(|z| {
                        (lot.rect.min_x.saturating_sub(6)..=lot.rect.max_x + 6).any(|x| {
                            matches!(
                                plan.occ.kind(x, z),
                                CellKind::Quay
                                    | CellKind::Dock
                                    | CellKind::Crane
                                    | CellKind::Ship
                                    | CellKind::Boat
                            )
                        })
                    })
            })
            .count();
        assert!(
            ship >= 9 && boat >= 8 && crane >= 16 && quay >= 8 && stalls >= 2,
            "harbour fleet/market ship={ship} boat={boat} crane={crane} quay={quay} stalls={stalls} all_stalls={all_stalls}"
        );
    }

    #[test]
    fn round25_shore_lots_have_footings() {
        let origin = town_in_cell(314_159, 0, 0);
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x + 40,
        );
        let plan = build_plan(314_159, origin, coast, PaletteKind::Sandstone);
        let vol = crate::stamp::fill_volume(&plan);
        let sea = plan.heights.sea_level;
        let mut checked = 0;
        for lot in &plan.lots {
            if !matches!(
                lot.kind,
                BuildingKind::Townhouse | BuildingKind::Timber | BuildingKind::Cottage
            ) {
                continue;
            }
            let mean = plan.heights.mean(
                lot.rect.min_x,
                lot.rect.min_z,
                lot.rect.max_x,
                lot.rect.max_z,
            );
            let floor = mean.max(sea + 2);
            for z in lot.rect.min_z..=lot.rect.max_z {
                for x in lot.rect.min_x..=lot.rect.max_x {
                    if plan.occ.kind(x, z) != CellKind::Building {
                        continue;
                    }
                    let bed = (plan.heights.height(x, z) - 1).min(sea);
                    if floor - bed <= 4 {
                        continue;
                    }
                    for y in bed..floor {
                        let solid = vol.get(x, y, z).is_some_and(|s| !s.is_air());
                        assert!(solid, "lot {} pillar gap at {x},{y},{z}", lot.id);
                    }
                    checked += 1;
                }
            }
        }
        assert!(
            plan.lots.len() >= 8,
            "desert coast should still pack houses, lots {}",
            plan.lots.len()
        );
        let _ = checked;
    }

    #[test]
    fn round26_desert_dome_covers_the_crossing() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Sandstone);
        let mut min_x = i32::MAX;
        let mut max_x = i32::MIN;
        let mut min_z = i32::MAX;
        let mut max_z = i32::MIN;
        let mut choir = 0;
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                if plan.occ.kind(x, z) != CellKind::CathedralChoir {
                    continue;
                }
                choir += 1;
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_z = min_z.min(z);
                max_z = max_z.max(z);
            }
        }
        let wide = (max_x - min_x + 1).min(max_z - min_z + 1);
        assert!(choir >= 80, "dome drum choir {choir}");
        assert!(
            wide >= 13,
            "dome occupancy should be 13–15 wide, got {wide}"
        );
    }

    #[test]
    fn round26_exploration_pois_scatter() {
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
        let oak = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let kinds: Vec<_> = oak.scenes.iter().map(|s| s.kind).collect();
        for need in [
            SceneKind::RuinedAbbey,
            SceneKind::BanditHideout,
            SceneKind::HermitTower,
            SceneKind::StoneCircle,
            SceneKind::Gallows,
        ] {
            assert!(kinds.contains(&need), "missing {need:?} in {kinds:?}");
        }
        let mut standing = 0;
        let mut gallows = 0;
        for z in oak.occ.bounds.min_z..=oak.occ.bounds.max_z {
            for x in oak.occ.bounds.min_x..=oak.occ.bounds.max_x {
                match oak.occ.kind(x, z) {
                    CellKind::StandingStone => standing += 1,
                    CellKind::Gallows => gallows += 1,
                    _ => {}
                }
            }
        }
        assert!(standing >= 6, "stone circle menhirs {standing}");
        assert!(gallows >= 1, "crossroads gallows {gallows}");
    }

    #[test]
    fn round26_cog_has_square_sail_and_sterncastle() {
        let origin = town_in_cell(314_159, 0, 0);
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x + 40,
        );
        let plan = build_plan(314_159, origin, coast, PaletteKind::Oak);
        let mut ship_cells = Vec::new();
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                if plan.occ.kind(x, z) == CellKind::Ship {
                    ship_cells.push((x, z));
                }
            }
        }
        let hull_min_x = ship_cells.iter().map(|c| c.0).min().unwrap_or(0);
        let hull_max_x = ship_cells.iter().map(|c| c.0).max().unwrap_or(0);
        let hull_min_z = ship_cells.iter().map(|c| c.1).min().unwrap_or(0);
        let hull_max_z = ship_cells.iter().map(|c| c.1).max().unwrap_or(0);
        assert!(
            ship_cells.len() >= 20,
            "cog hull {} {}x{}",
            ship_cells.len(),
            hull_max_x - hull_min_x + 1,
            hull_max_z - hull_min_z + 1
        );
        let volume = crate::stamp::fill_volume(&plan);
        let sea = plan.heights.sea_level;
        let mut wool = Vec::new();
        let mut fence_below = 0;
        let mut stern_deck = 0;
        for &(x, z) in &ship_cells {
            for y in sea - 3..=sea + 16 {
                let Some(state) = volume.get(x, y, z) else {
                    continue;
                };
                let id = pumpkin_data::Block::from_state_id(state.id).id;
                if id == pumpkin_data::Block::WHITE_WOOL.id {
                    wool.push((x, y, z));
                }
                if id == pumpkin_data::Block::DARK_OAK_FENCE.id && y <= sea {
                    fence_below += 1;
                }
                if id == pumpkin_data::Block::DARK_OAK_PLANKS.id && y >= sea + 3 {
                    stern_deck += 1;
                }
            }
        }
        let min_x = wool.iter().map(|c| c.0).min().unwrap_or(0);
        let max_x = wool.iter().map(|c| c.0).max().unwrap_or(0);
        let min_z = wool.iter().map(|c| c.2).min().unwrap_or(0);
        let max_z = wool.iter().map(|c| c.2).max().unwrap_or(0);
        let min_y = wool.iter().map(|c| c.1).min().unwrap_or(0);
        let max_y = wool.iter().map(|c| c.1).max().unwrap_or(0);
        let span_xz = (max_x - min_x + 1).max(max_z - min_z + 1);
        let span_y = max_y - min_y + 1;
        assert!(
            span_xz >= 5 && span_y >= 6 && wool.len() >= 30,
            "square sail {span_xz}×{span_y} n={} hull={} {}x{}",
            wool.len(),
            ship_cells.len(),
            hull_max_x - hull_min_x + 1,
            hull_max_z - hull_min_z + 1
        );
        assert!(stern_deck >= 8, "sterncastle deck {stern_deck}");
        assert!(fence_below >= 1, "rudder below waterline {fence_below}");
    }

    #[test]
    fn round26_gold_dome_is_a_hemisphere() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Sandstone);
        let volume = crate::stamp::fill_volume(&plan);
        let mut gold = Vec::new();
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                if plan.occ.kind(x, z) != CellKind::CathedralChoir {
                    continue;
                }
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = pumpkin_data::Block::from_state_id(state.id).id;
                    if id == pumpkin_data::Block::GOLD_BLOCK.id
                        || id == pumpkin_data::Block::YELLOW_TERRACOTTA.id
                        || id == pumpkin_data::Block::ORANGE_TERRACOTTA.id
                    {
                        gold.push((x, y, z));
                    }
                }
            }
        }
        let min_x = gold.iter().map(|c| c.0).min().unwrap_or(0);
        let max_x = gold.iter().map(|c| c.0).max().unwrap_or(0);
        let min_z = gold.iter().map(|c| c.2).min().unwrap_or(0);
        let max_z = gold.iter().map(|c| c.2).max().unwrap_or(0);
        let min_y = gold.iter().map(|c| c.1).min().unwrap_or(0);
        let max_y = gold.iter().map(|c| c.1).max().unwrap_or(0);
        let wide = (max_x - min_x + 1).min(max_z - min_z + 1);
        let tall = max_y - min_y + 1;
        assert!(
            wide >= 13 && tall >= 6 && gold.len() >= 80,
            "dome {wide}×{wide} h={tall} n={}",
            gold.len()
        );
    }

    #[test]
    fn round27_cog_has_pointed_bow_yard_and_billow() {
        let origin = town_in_cell(314_159, 0, 0);
        let coast = HeightGrid::synthetic_coast(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            58,
            origin.x + 40,
        );
        let plan = build_plan(314_159, origin, coast, PaletteKind::Oak);
        let mut ship_cells = Vec::new();
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                if plan.occ.kind(x, z) == CellKind::Ship {
                    ship_cells.push((x, z));
                }
            }
        }
        let min_x = ship_cells.iter().map(|c| c.0).min().unwrap_or(0);
        let max_x = ship_cells.iter().map(|c| c.0).max().unwrap_or(0);
        let min_z = ship_cells.iter().map(|c| c.1).min().unwrap_or(0);
        let max_z = ship_cells.iter().map(|c| c.1).max().unwrap_or(0);
        let keel = (max_x - min_x + 1).max(max_z - min_z + 1);
        assert!(
            (15..=19).contains(&keel),
            "cog keel should be 15–19, got {keel}"
        );
        let volume = crate::stamp::fill_volume(&plan);
        let sea = plan.heights.sea_level;
        let mut wool = Vec::new();
        let mut spruce = 0;
        let mut dark = 0;
        let mut banner = 0;
        let mut mast_top = sea;
        let mut chain = 0;
        let along_x = (max_x - min_x) >= (max_z - min_z);
        let bow_along = if along_x { min_x } else { min_z };
        let mut bow_beam = 0;
        for &(x, z) in &ship_cells {
            let along = if along_x { x } else { z };
            for y in sea - 3..=sea + 22 {
                let Some(state) = volume.get(x, y, z) else {
                    continue;
                };
                let id = pumpkin_data::Block::from_state_id(state.id).id;
                if id == pumpkin_data::Block::WHITE_WOOL.id {
                    wool.push((x, y, z));
                }
                if id == pumpkin_data::Block::SPRUCE_PLANKS.id {
                    spruce += 1;
                }
                if id == pumpkin_data::Block::DARK_OAK_PLANKS.id {
                    dark += 1;
                }
                if id == pumpkin_data::Block::WHITE_BANNER.id {
                    banner += 1;
                }
                if id == pumpkin_data::Block::SPRUCE_LOG.id {
                    mast_top = mast_top.max(y);
                }
                if id == pumpkin_data::Block::IRON_CHAIN.id {
                    chain += 1;
                }
                if along == bow_along
                    && y >= sea
                    && (id == pumpkin_data::Block::DARK_OAK_PLANKS.id
                        || id == pumpkin_data::Block::SPRUCE_PLANKS.id
                        || id == pumpkin_data::Block::DARK_OAK_LOG.id)
                {
                    bow_beam += 1;
                }
            }
        }
        let wool_along: std::collections::BTreeSet<i32> = wool
            .iter()
            .map(|c| if along_x { c.0 } else { c.2 })
            .collect();
        assert!(
            spruce >= 8 && dark >= 8,
            "two wood tones spruce={spruce} dark={dark}"
        );
        assert!(banner >= 1, "masthead flag {banner}");
        assert!(mast_top >= sea + 12, "mast {mast_top} sea={sea}");
        assert!(chain >= 2, "rigging chains {chain}");
        assert!(
            wool_along.len() >= 2,
            "billowed sail should occupy offset columns {wool_along:?}"
        );
        assert!(
            bow_beam <= 6,
            "pointed bow should be a few cells, {bow_beam}"
        );
        let mut forecastle = 0;
        let mut high_log = 0;
        for &(x, z) in &ship_cells {
            for y in sea + 4..=sea + 12 {
                let Some(state) = volume.get(x, y, z) else {
                    continue;
                };
                let id = pumpkin_data::Block::from_state_id(state.id).id;
                if id == pumpkin_data::Block::DARK_OAK_PLANKS.id
                    || id == pumpkin_data::Block::SPRUCE_PLANKS.id
                    || id == pumpkin_data::Block::SPRUCE_SLAB.id
                {
                    forecastle += 1;
                }
                if id == pumpkin_data::Block::DARK_OAK_LOG.id {
                    high_log += 1;
                }
            }
        }
        assert!(
            forecastle + high_log >= 6,
            "sheer/forecastle planks={forecastle} logs={high_log}"
        );
    }

    #[test]
    fn round27_abbey_is_roofless_gothic_nave() {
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
        let abbey = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::RuinedAbbey)
            .expect("ruined abbey");
        let mut ruin = 0;
        let mut interior_ruin = 0;
        let mut graves = 0;
        let mut arcade = 0;
        for z in abbey.rect.min_z..=abbey.rect.max_z {
            for x in abbey.rect.min_x..=abbey.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Ruin => {
                        ruin += 1;
                        let edge = crate::geom::Dir::ALL
                            .iter()
                            .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) != CellKind::Ruin);
                        if !edge {
                            interior_ruin += 1;
                        }
                    }
                    CellKind::Grave | CellKind::Lychgate => graves += 1,
                    CellKind::Arcade => arcade += 1,
                    _ => {}
                }
            }
        }
        assert!(ruin >= 40, "nave walls {ruin}");
        assert!(
            interior_ruin * 3 < ruin,
            "nave should be walls not a filled box interior={interior_ruin} ruin={ruin}"
        );
        assert!(graves >= 6, "abbey graveyard {graves}");
        assert!(arcade >= 6, "cloister arcade {arcade}");
        let volume = crate::stamp::fill_volume(&plan);
        let mut wall_h = Vec::new();
        let mut vines = 0;
        let mut bars = 0;
        let mut slabs = 0;
        for z in abbey.rect.min_z..=abbey.rect.max_z {
            for x in abbey.rect.min_x..=abbey.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::Ruin {
                    continue;
                }
                let ground = plan.heights.height(x, z) - 1;
                let mut top = ground;
                for y in ground..=ground + 22 {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = pumpkin_data::Block::from_state_id(state.id).id;
                    if id == pumpkin_data::Block::VINE.id {
                        vines += 1;
                    }
                    if id == pumpkin_data::Block::IRON_BARS.id {
                        bars += 1;
                    }
                    if id == pumpkin_data::Block::STONE_SLAB.id
                        || id == pumpkin_data::Block::COBBLESTONE_SLAB.id
                        || id == pumpkin_data::Block::SPRUCE_SLAB.id
                    {
                        slabs += 1;
                    }
                    if !state.is_air()
                        && id != pumpkin_data::Block::VINE.id
                        && id != pumpkin_data::Block::IRON_BARS.id
                    {
                        top = y;
                    }
                }
                wall_h.push(top - ground);
            }
        }
        let tall = wall_h.iter().copied().max().unwrap_or(0);
        let short = wall_h.iter().copied().min().unwrap_or(0);
        assert!(tall >= 10, "broken gable should be tall, {tall}");
        assert!(tall - short >= 4, "jagged ruin heights {short}..{tall}");
        assert!(vines >= 8, "ivy {vines}");
        assert!(bars >= 2, "tracery bars {bars}");
        assert!(slabs <= 4, "nave should stay roofless, slabs={slabs}");
        let arcade_h: Vec<_> = {
            let mut hs = Vec::new();
            for z in abbey.rect.min_z..=abbey.rect.max_z {
                for x in abbey.rect.min_x..=abbey.rect.max_x {
                    if plan.occ.kind(x, z) != CellKind::Arcade {
                        continue;
                    }
                    let ground = plan.heights.height(x, z) - 1;
                    let mut top = ground;
                    for y in ground..=ground + 14 {
                        if volume.get(x, y, z).is_some_and(|s| !s.is_air()) {
                            top = y;
                        }
                    }
                    hs.push(top - ground);
                }
            }
            hs
        };
        let amax = arcade_h.iter().copied().max().unwrap_or(0);
        let amin = arcade_h.iter().copied().min().unwrap_or(0);
        assert!(amax - amin >= 2, "arcade column heights {amin}..{amax}");
    }

    #[test]
    fn round27_castle_ruin_and_richer_pois() {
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
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        for need in [
            SceneKind::CastleRuin,
            SceneKind::HermitTower,
            SceneKind::BanditHideout,
            SceneKind::StoneCircle,
        ] {
            assert!(kinds.contains(&need), "missing {need:?} in {kinds:?}");
        }
        let castle = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::CastleRuin)
            .unwrap();
        let mut curtain = 0;
        let mut keep_ring = 0;
        for z in castle.rect.min_z..=castle.rect.max_z {
            for x in castle.rect.min_x..=castle.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::Ruin {
                    continue;
                }
                curtain += 1;
                let blob_w = {
                    let mut x0 = x;
                    let mut x1 = x;
                    while plan.occ.kind(x0 - 1, z) == CellKind::Ruin {
                        x0 -= 1;
                    }
                    while plan.occ.kind(x1 + 1, z) == CellKind::Ruin {
                        x1 += 1;
                    }
                    x1 - x0 + 1
                };
                if blob_w <= 9 {
                    keep_ring += 1;
                }
            }
        }
        assert!(curtain >= 40, "castle ruin curtain {curtain}");
        assert!(keep_ring >= 12, "keep stump ring {keep_ring}");
        let hermit = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::HermitTower)
            .unwrap();
        let mut posts = 0;
        let mut garden = 0;
        for z in hermit.rect.min_z..=hermit.rect.max_z {
            for x in hermit.rect.min_x..=hermit.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::WatchPost => posts += 1,
                    CellKind::Orchard => garden += 1,
                    _ => {}
                }
            }
        }
        assert!(posts >= 9, "hermit drum {posts}");
        assert!(garden >= 2, "hermit garden {garden}");
        let stones = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::StoneCircle)
            .map_or(0, |s| {
                let mut n = 0;
                for z in s.rect.min_z..=s.rect.max_z {
                    for x in s.rect.min_x..=s.rect.max_x {
                        if plan.occ.kind(x, z) == CellKind::StandingStone {
                            n += 1;
                        }
                    }
                }
                n
            });
        assert!(stones >= 12, "stone circle menhirs {stones}");
        let bandit = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::BanditHideout)
            .unwrap();
        let mut look = 0;
        let mut tents = 0;
        let mut trench = 0;
        for z in bandit.rect.min_z..=bandit.rect.max_z {
            for x in bandit.rect.min_x..=bandit.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::WatchPost => look += 1,
                    CellKind::Tent | CellKind::WarTent => tents += 1,
                    CellKind::SiegeTrench => trench += 1,
                    _ => {}
                }
            }
        }
        assert!(look >= 4, "bandit lookout {look}");
        assert!(tents >= 3, "bandit tents {tents}");
        assert!(trench >= 20, "bandit ravine {trench}");
        let volume = crate::stamp::fill_volume(&plan);
        let hermit_h = {
            let mut h = 0;
            for z in hermit.rect.min_z..=hermit.rect.max_z {
                for x in hermit.rect.min_x..=hermit.rect.max_x {
                    if plan.occ.kind(x, z) != CellKind::WatchPost {
                        continue;
                    }
                    let ground = plan.heights.height(x, z) - 1;
                    for y in ground..=ground + 24 {
                        if volume.get(x, y, z).is_some_and(|s| !s.is_air()) {
                            h = h.max(y - ground);
                        }
                    }
                }
            }
            h
        };
        assert!(hermit_h >= 14, "hermit tower {hermit_h}");
        let stone_h = {
            let mut h = 0;
            let scene = plan
                .scenes
                .iter()
                .find(|s| s.kind == SceneKind::StoneCircle)
                .unwrap();
            for z in scene.rect.min_z..=scene.rect.max_z {
                for x in scene.rect.min_x..=scene.rect.max_x {
                    if plan.occ.kind(x, z) != CellKind::StandingStone {
                        continue;
                    }
                    let ground = plan.heights.height(x, z) - 1;
                    for y in ground..=ground + 12 {
                        if volume.get(x, y, z).is_some_and(|s| !s.is_air()) {
                            h = h.max(y - ground);
                        }
                    }
                }
            }
            h
        };
        assert!(stone_h >= 5, "menhirs {stone_h}");
    }

    #[test]
    fn round28_open_bandit_and_hinterland_set_pieces() {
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
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        let bandit = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::BanditHideout)
            .expect("bandit hideout");
        let mut look = 0;
        let mut tents = 0;
        let mut tent_blobs = 0;
        let mut loot = 0;
        let mut palisade = 0;
        let mut court = 0;
        for z in bandit.rect.min_z..=bandit.rect.max_z {
            for x in bandit.rect.min_x..=bandit.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::WatchPost => look += 1,
                    CellKind::Tent | CellKind::WarTent => {
                        tents += 1;
                        let left = plan.occ.kind(x - 1, z);
                        let up = plan.occ.kind(x, z - 1);
                        if !matches!(left, CellKind::Tent | CellKind::WarTent)
                            && !matches!(up, CellKind::Tent | CellKind::WarTent)
                        {
                            tent_blobs += 1;
                        }
                    }
                    CellKind::LootPile => loot += 1,
                    CellKind::Palisade => palisade += 1,
                    CellKind::CampCourt => court += 1,
                    _ => {}
                }
            }
        }
        assert!(look >= 9, "stilt lookout {look}");
        assert!(tents >= 12, "wool tent cells {tents}");
        assert!(tent_blobs >= 3, "separate tents {tent_blobs}");
        assert!(loot >= 2, "loot pile {loot}");
        assert!(palisade >= 8, "palisade ring {palisade}");
        assert!(
            palisade < 80,
            "staked palisade, not a timber box {palisade}"
        );
        assert!(court >= 8, "open camp court {court}");
        assert!(court < 80, "fire pad not a filled court {court}");
        assert!(
            kinds.contains(&SceneKind::RoadsideInn) || kinds.contains(&SceneKind::CharcoalCamp),
            "inn or charcoal in {kinds:?}"
        );
        if let Some(inn) = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::RoadsideInn)
        {
            let mut tavern = 0;
            let mut barn = 0;
            let mut yard = 0;
            let mut well = 0;
            let mut wagon = 0;
            let mut eaves = 0;
            for lot in &plan.lots {
                if !inn.rect.intersects(lot.rect) {
                    continue;
                }
                match lot.kind {
                    BuildingKind::Tavern => tavern += 1,
                    BuildingKind::Barn => barn += 1,
                    _ => {}
                }
            }
            for z in inn.rect.min_z..=inn.rect.max_z {
                for x in inn.rect.min_x..=inn.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Plaza => yard += 1,
                        CellKind::Well => well += 1,
                        CellKind::Wagon => wagon += 1,
                        CellKind::Eave => eaves += 1,
                        _ => {}
                    }
                }
            }
            assert!(tavern >= 1, "inn tavern");
            assert!(barn >= 1, "inn stable");
            assert!(yard >= 4, "coaching yard {yard}");
            assert!(well >= 4, "inn well {well}");
            assert!(wagon >= 2, "parked wagon {wagon}");
            assert!(eaves >= 8, "tavern jetty eaves {eaves}");
        }
        if let Some(camp) = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::CharcoalCamp)
        {
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::Cottage && camp.rect.intersects(lot.rect)
                }),
                "charcoal hut"
            );
        }
        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let toll = river_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::TollBridge)
            .expect("toll bridge");
        let mut bridge = 0;
        for z in toll.rect.min_z..=toll.rect.max_z {
            for x in toll.rect.min_x..=toll.rect.max_x {
                if river_plan.occ.kind(x, z) == CellKind::Bridge {
                    bridge += 1;
                }
            }
        }
        assert!(bridge >= 8, "toll deck {bridge}");
        assert!(
            river_plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Watchtower && toll.rect.intersects(lot.rect)
            }),
            "toll gatehouse"
        );
        let river_volume = crate::stamp::fill_volume(&river_plan);
        let river_float = crate::watertight::check_floating_fragments(&river_plan, &river_volume);
        assert!(
            river_float.is_empty(),
            "toll floating fragments:\n{}",
            river_float.join("\n")
        );
        let river_check = crate::watertight::check_town(&river_plan, &river_volume);
        assert!(
            river_check
                .failures()
                .into_iter()
                .all(|b| !b.name.contains("Watchtower")),
            "toll gatehouse should stay watertight: {}",
            river_check.summary()
        );
        let volume = crate::stamp::fill_volume(&plan);
        let check = crate::watertight::check_town(&plan, &volume);
        let inn_fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("Tavern")
                    || b.name.contains("Barn")
                    || b.name.contains("Cottage")
                    || b.name.contains("Watchtower")
            })
            .map(|b| b.name.clone())
            .collect();
        assert!(
            inn_fails.is_empty(),
            "enclosed set pieces should stay watertight: {inn_fails:?}"
        );
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        assert!(
            floating.is_empty(),
            "floating fragments:\n{}",
            floating.join("\n")
        );
    }

    fn poi_road_reaches_gate(plan: &crate::plan::TownPlan, kind: SceneKind) -> bool {
        let Some(scene) = plan.scenes.iter().find(|s| s.kind == kind) else {
            return true;
        };
        plan.roads.iter().any(|road| {
            let near_scene = road
                .points
                .iter()
                .any(|p| scene.rect.inflate(10).contains(p[0], p[1]));
            let near_gate = plan.gates.iter().any(|gate| {
                gate.kind == crate::info::GateKind::Town
                    && road
                        .points
                        .iter()
                        .any(|p| (p[0] - gate.x).abs() + (p[1] - gate.z).abs() < 16)
            });
            near_scene && near_gate
        })
    }

    #[test]
    fn round29_inn_spread_camp_and_poi_roads() {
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
        let bandit = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::BanditHideout)
            .expect("bandit hideout");
        assert!(
            bandit.rect.width() >= 28 && bandit.rect.depth() >= 22,
            "spread camp {}x{}",
            bandit.rect.width(),
            bandit.rect.depth()
        );
        let mut tents = Vec::new();
        let mut green = 0;
        let mut court = 0;
        for z in bandit.rect.min_z..=bandit.rect.max_z {
            for x in bandit.rect.min_x..=bandit.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Tent | CellKind::WarTent => {
                        let left = plan.occ.kind(x - 1, z);
                        let up = plan.occ.kind(x, z - 1);
                        if !matches!(left, CellKind::Tent | CellKind::WarTent)
                            && !matches!(up, CellKind::Tent | CellKind::WarTent)
                        {
                            tents.push((x, z));
                        }
                    }
                    CellKind::Green => green += 1,
                    CellKind::CampCourt => court += 1,
                    _ => {}
                }
            }
        }
        assert!(tents.len() >= 3, "separate tents {}", tents.len());
        let mut gap = i32::MAX;
        for (i, a) in tents.iter().enumerate() {
            for b in tents.iter().skip(i + 1) {
                gap = gap.min((a.0 - b.0).abs().max((a.1 - b.1).abs()));
            }
        }
        assert!(gap >= 6, "open ground between tents {gap}");
        assert!(
            green > court,
            "grass between palisade and fire {green}/{court}"
        );
        if plan.scenes.iter().any(|s| s.kind == SceneKind::RoadsideInn) {
            assert!(
                poi_road_reaches_gate(&plan, SceneKind::RoadsideInn),
                "inn road to a city gate"
            );
        }
        assert!(
            poi_road_reaches_gate(&plan, SceneKind::RuinedAbbey),
            "abbey road to a city gate"
        );
        assert!(
            poi_road_reaches_gate(&plan, SceneKind::CastleRuin),
            "ruin road to a city gate"
        );
        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        if river_plan
            .scenes
            .iter()
            .any(|s| s.kind == SceneKind::TollBridge)
        {
            assert!(
                poi_road_reaches_gate(&river_plan, SceneKind::TollBridge),
                "toll road to a city gate"
            );
        }
    }

    #[test]
    fn round30_market_mill_beacon_and_tourney() {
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
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::WalledMarket) || kinds.contains(&SceneKind::Beacon),
            "walled market or beacon in {kinds:?}"
        );
        if let Some(market) = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::WalledMarket)
        {
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::TownHall && market.rect.intersects(lot.rect)
                }),
                "guildhall"
            );
            assert!(
                plan.lots
                    .iter()
                    .filter(
                        |lot| lot.kind == BuildingKind::Stall && market.rect.intersects(lot.rect)
                    )
                    .count()
                    >= 1,
                "market stalls"
            );
            let mut palisade = 0;
            let mut plaza = 0;
            for z in market.rect.min_z..=market.rect.max_z {
                for x in market.rect.min_x..=market.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Palisade | CellKind::PalisadeGate => palisade += 1,
                        CellKind::Plaza => plaza += 1,
                        _ => {}
                    }
                }
            }
            assert!(palisade >= 8, "market palisade {palisade}");
            assert!(plaza >= 8, "market square {plaza}");
        }
        if let Some(beacon) = plan.scenes.iter().find(|s| s.kind == SceneKind::Beacon) {
            let mut fires = 0;
            for z in beacon.rect.min_z..=beacon.rect.max_z {
                for x in beacon.rect.min_x..=beacon.rect.max_x {
                    if plan.occ.kind(x, z) == CellKind::Beacon {
                        fires += 1;
                    }
                }
            }
            assert!(fires >= 4, "beacon pad {fires}");
        }
        if let Some(tourney) = plan.scenes.iter().find(|s| s.kind == SceneKind::Tourney) {
            let (tx, tz) = tourney.rect.center();
            let (kx, kz) = plan.castle.keep.center();
            let dist = (tx - kx).abs() + (tz - kz).abs();
            assert!(
                dist < 220,
                "tourney should sit near the castle, dist {dist}"
            );
            let mut lists = 0;
            for z in tourney.rect.min_z..=tourney.rect.max_z {
                for x in tourney.rect.min_x..=tourney.rect.max_x {
                    if plan.occ.kind(x, z) == CellKind::TourneyList {
                        lists += 1;
                    }
                }
            }
            assert!(lists >= 20, "jousting lists {lists}");
            let mut tents = 0;
            let mut stands = 0;
            for z in tourney.rect.min_z..=tourney.rect.max_z {
                for x in tourney.rect.min_x..=tourney.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Tent => tents += 1,
                        CellKind::TourneyStand => stands += 1,
                        _ => {}
                    }
                }
            }
            assert!(tents >= 20, "pavilion tents {tents}");
            assert!(stands >= 20, "stands and royal box {stands}");
        }
        let bandit = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::BanditHideout)
            .expect("bandit hideout");
        let mut look = 0;
        let mut loot = 0;
        let mut wagon = 0;
        for z in bandit.rect.min_z..=bandit.rect.max_z {
            for x in bandit.rect.min_x..=bandit.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::WatchPost => look += 1,
                    CellKind::LootPile => loot += 1,
                    CellKind::Wagon => wagon += 1,
                    _ => {}
                }
            }
        }
        assert!(look >= 12, "two lookouts {look}");
        assert!(loot >= 3, "loot piles {loot}");
        assert!(wagon >= 2, "stolen wagon {wagon}");
        let volume = crate::stamp::fill_volume(&plan);
        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("TownHall")
                    || b.name.contains("Stall")
                    || b.name.contains("Barn")
                    || b.name.contains("Watermill")
                    || b.name.contains("Cottage")
            })
            .map(|b| b.name.clone())
            .collect();
        assert!(
            fails.is_empty(),
            "enclosed set pieces should stay watertight: {fails:?}"
        );
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        assert!(
            floating.is_empty(),
            "floating fragments:\n{}",
            floating.join("\n")
        );
        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let mill = river_plan
            .scenes
            .iter()
            .find(|s| matches!(s.kind, SceneKind::MillHamlet | SceneKind::Riverside))
            .expect("mill hamlet or riverside mill");
        assert!(
            river_plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Watermill && mill.rect.intersects(lot.rect)
            }),
            "water mill"
        );
        let mut wheel = 0;
        let mut race = 0;
        for z in mill.rect.min_z..=mill.rect.max_z {
            for x in mill.rect.min_x..=mill.rect.max_x {
                match river_plan.occ.kind(x, z) {
                    CellKind::WaterWheel => wheel += 1,
                    CellKind::MillRace | CellKind::Sluice => race += 1,
                    _ => {}
                }
            }
        }
        assert!(wheel >= 8, "water wheel {wheel}");
        assert!(race >= 1, "mill race {race}");
        assert!(
            river_plan
                .lots
                .iter()
                .any(|lot| lot.kind == BuildingKind::Barn),
            "granary barn"
        );
        let river_volume = crate::stamp::fill_volume(&river_plan);
        let river_float = crate::watertight::check_floating_fragments(&river_plan, &river_volume);
        assert!(
            river_float.is_empty(),
            "mill floating fragments:\n{}",
            river_float.join("\n")
        );
    }

    #[test]
    fn round31_priory_vineyard_quarry_siege_and_riverside() {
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
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        if let Some(abbey) = plan.scenes.iter().find(|s| s.kind == SceneKind::Monastery) {
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::Monastery && abbey.rect.intersects(lot.rect)
                }),
                "priory nave"
            );
            assert!(
                plan.lots.iter().any(|lot| {
                    matches!(
                        lot.kind,
                        BuildingKind::ChapterHouse | BuildingKind::Scriptorium
                    ) && abbey.rect.intersects(lot.rect)
                }),
                "chapter house or scriptorium"
            );
            let mut herbs = 0;
            let mut arcade = 0;
            for z in abbey.rect.min_z..=abbey.rect.max_z {
                for x in abbey.rect.min_x..=abbey.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::HerbGarden => herbs += 1,
                        CellKind::Arcade => arcade += 1,
                        _ => {}
                    }
                }
            }
            assert!(arcade >= 8, "cloister arcade {arcade}");
            assert!(herbs >= 8, "herb garden {herbs}");
        }
        if let Some(yard) = plan.scenes.iter().find(|s| s.kind == SceneKind::Vineyard) {
            let mut vines = 0;
            let mut retain = 0;
            for z in yard.rect.min_z..=yard.rect.max_z {
                for x in yard.rect.min_x..=yard.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Vine => vines += 1,
                        CellKind::Retaining => retain += 1,
                        _ => {}
                    }
                }
            }
            assert!(vines >= 20, "terraced vines {vines}");
            assert!(retain >= 8, "vineyard terraces {retain}");
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::Winepress && yard.rect.intersects(lot.rect)
                }),
                "press house"
            );
        }
        if let Some(quarry) = plan.scenes.iter().find(|s| s.kind == SceneKind::Quarry) {
            let mut cranes = 0;
            let mut stone = 0;
            let mut rails = 0;
            let mut pit = 0;
            let mut sails = 0;
            let crop = quarry.rect.inflate(2);
            for z in crop.min_z..=crop.max_z {
                for x in crop.min_x..=crop.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Crane => cranes += 1,
                        CellKind::CutStone => stone += 1,
                        CellKind::MineRail => rails += 1,
                        CellKind::CampCourt => pit += 1,
                        CellKind::WindSail => sails += 1,
                        _ => {}
                    }
                }
            }
            assert!(cranes >= 8, "quarry cranes {cranes}");
            assert!(stone >= 8, "cut stone {stone}");
            assert!(pit >= 24, "stepped quarry pit {pit}");
            assert!(rails + pit >= 24, "cart track {rails}");
            assert_eq!(sails, 0, "mill sails in the quarry crop");
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::Blacksmith && quarry.rect.intersects(lot.rect)
                }),
                "mason's lodge"
            );
        } else {
            assert!(
                kinds.contains(&SceneKind::Mine) || kinds.contains(&SceneKind::CastleRuin),
                "quarry or a hillside stand-in in {kinds:?}"
            );
        }
        if let Some(camp) = plan.scenes.iter().find(|s| s.kind == SceneKind::SiegeCamp) {
            let (cx, cz) = camp.rect.center();
            let (kx, kz) = plan.castle.keep.center();
            let dist = (cx - kx).abs() + (cz - kz).abs();
            assert!(dist < 240, "siege camp beside the castle, dist {dist}");
            let mut palisade = 0;
            let mut trebs = 0;
            let mut treb_inside = 0;
            let mut tents = 0;
            let mut trench = 0;
            let mut bank = 0;
            for z in camp.rect.min_z..=camp.rect.max_z {
                for x in camp.rect.min_x..=camp.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Palisade | CellKind::PalisadeWalk | CellKind::PalisadeGate => {
                            palisade += 1;
                        }
                        CellKind::SiegeTreb => {
                            trebs += 1;
                            if Dir::ALL.iter().any(|dir| {
                                matches!(
                                    plan.occ.kind(x + dir.dx(), z + dir.dz()),
                                    CellKind::PalisadeWalk | CellKind::Tent | CellKind::WarTent
                                )
                            }) {
                                treb_inside += 1;
                            }
                        }
                        CellKind::Tent | CellKind::WarTent => tents += 1,
                        CellKind::SiegeTrench => trench += 1,
                        CellKind::MineSpoil => bank += 1,
                        _ => {}
                    }
                }
            }
            assert!(palisade >= 12, "siege palisade {palisade}");
            assert!(trebs >= 24, "trebuchets {trebs}");
            assert_eq!(treb_inside, 0, "trebuchets inside the palisade");
            assert!(tents >= 24, "siege tent rows {tents}");
            assert!(trench >= 8, "ditch {trench}");
            assert!(bank >= 8, "earth bank {bank}");
        }
        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let riverside = river_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Riverside)
            .expect("riverside village");
        let mut bridge = 0;
        let mut ford = 0;
        let mut weir = 0;
        for z in riverside.rect.min_z..=riverside.rect.max_z {
            for x in riverside.rect.min_x..=riverside.rect.max_x {
                match river_plan.occ.kind(x, z) {
                    CellKind::Bridge => bridge += 1,
                    CellKind::Ford => ford += 1,
                    CellKind::Weir => weir += 1,
                    _ => {}
                }
            }
        }
        assert!(bridge >= 8, "stone bridge {bridge}");
        assert!(ford >= 6, "cobble ford {ford}");
        assert!(weir >= 4, "fishing weirs {weir}");
        assert!(
            river_plan
                .lots
                .iter()
                .filter(|lot| {
                    lot.kind == BuildingKind::Cottage && riverside.rect.intersects(lot.rect)
                })
                .count()
                >= 1,
            "riverside cottages"
        );
    }

    #[test]
    fn round33_open_harbour_shipyard() {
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
        if let Some(lodge) = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::HuntingLodge)
        {
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::HuntingLodge && lodge.rect.intersects(lot.rect)
                }),
                "furnished hunting lodge"
            );
            let mut park = 0;
            let mut kennels = 0;
            for z in lodge.rect.min_z..=lodge.rect.max_z {
                for x in lodge.rect.min_x..=lodge.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Pasture | CellKind::FieldWall | CellKind::Orchard => park += 1,
                        CellKind::Cage => kennels += 1,
                        _ => {}
                    }
                }
            }
            assert!(park >= 20, "deer park {park}");
            assert!(kennels >= 8, "kennels {kennels}");
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::Barn && lodge.rect.intersects(lot.rect)
                }),
                "stables"
            );
        }
        if let Some(manor) = plan.scenes.iter().find(|s| s.kind == SceneKind::Manor) {
            let mut motte = 0;
            let mut keep = 0;
            let mut palisade = 0;
            let mut ditch = 0;
            for z in manor.rect.min_z..=manor.rect.max_z {
                for x in manor.rect.min_x..=manor.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::WatchPost => motte += 1,
                        CellKind::FortressKeep => keep += 1,
                        CellKind::Palisade | CellKind::PalisadeGate => palisade += 1,
                        CellKind::SiegeTrench => ditch += 1,
                        _ => {}
                    }
                }
            }
            assert!(motte >= 24, "motte mound {motte}");
            assert!(keep >= 16, "motte keep {keep}");
            assert!(palisade >= 20, "bailey palisade {palisade}");
            assert!(ditch >= 8, "motte ditch {ditch}");
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::TownHall && manor.rect.intersects(lot.rect)
                }),
                "bailey hall"
            );
        }
        if let Some(fest) = plan.scenes.iter().find(|s| s.kind == SceneKind::Festival) {
            let mut pole = 0;
            let mut cross = 0;
            let mut pillory = 0;
            for z in fest.rect.min_z..=fest.rect.max_z {
                for x in fest.rect.min_x..=fest.rect.max_x {
                    match plan.occ.kind(x, z) {
                        CellKind::Maypole => pole += 1,
                        CellKind::MarketCross => cross += 1,
                        CellKind::Pillory => pillory += 1,
                        _ => {}
                    }
                }
            }
            assert!(pole >= 4, "maypole {pole}");
            assert!(cross >= 4, "market cross {cross}");
            assert!(pillory >= 2, "pillory {pillory}");
        }
        if let Some(mill) = plan.scenes.iter().find(|s| s.kind == SceneKind::RidgeMill) {
            let mut sails = 0;
            for z in mill.rect.min_z..=mill.rect.max_z {
                for x in mill.rect.min_x..=mill.rect.max_x {
                    if plan.occ.kind(x, z) == CellKind::WindSail {
                        sails += 1;
                    }
                }
            }
            assert!(
                plan.lots.iter().any(|lot| {
                    lot.kind == BuildingKind::Windmill && mill.rect.intersects(lot.rect)
                }),
                "ridge mill tower"
            );
            assert!(sails >= 8, "attached mill sails {sails}");
        }
        let water = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 40,
        );
        let harbour_plan = build_plan(3, origin, water, PaletteKind::Oak);
        assert!(
            harbour_plan
                .scenes
                .iter()
                .all(|s| s.kind != SceneKind::Shipyard),
            "shipyard stays unplaced"
        );
        let harbour = harbour_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Harbour)
            .expect("harbour");
        let mut slip = 0;
        let mut rope = 0;
        let mut pit = 0;
        let mut quay = 0;
        let mut dock = 0;
        for z in harbour_plan.bounds.min_z..=harbour_plan.bounds.max_z {
            for x in harbour_plan.bounds.min_x..=harbour_plan.bounds.max_x {
                match harbour_plan.occ.kind(x, z) {
                    CellKind::Slipway => slip += 1,
                    CellKind::Ropewalk => rope += 1,
                    CellKind::Sawpit => pit += 1,
                    CellKind::Quay if harbour.rect.contains(x, z) => quay += 1,
                    CellKind::Dock if harbour.rect.contains(x, z) => dock += 1,
                    _ => {}
                }
            }
        }
        assert_eq!(slip, 0, "leftover slipway {slip}");
        assert_eq!(rope, 0, "leftover ropewalk {rope}");
        assert_eq!(pit, 0, "leftover sawpit {pit}");
        assert!(quay + dock >= 8, "harbour quay/dock {quay}+{dock}");
        let volume = crate::stamp::fill_volume(&harbour_plan);
        let sea = harbour_plan.heights.sea_level;
        let mut shore_pits = 0;
        for z in harbour.rect.min_z..=harbour.rect.max_z {
            for x in harbour.rect.min_x..=harbour.rect.max_x {
                if !harbour_plan.heights.is_dry(x, z) {
                    continue;
                }
                if !crate::geom::Dir::ALL
                    .iter()
                    .any(|dir| !harbour_plan.heights.is_dry(x + dir.dx(), z + dir.dz()))
                {
                    continue;
                }
                let top = volume.top(x, z).map_or(sea - 8, |(y, _)| y);
                if top + 3 < sea {
                    shore_pits += 1;
                }
            }
        }
        assert_eq!(shore_pits, 0, "shore pits where the yard was {shore_pits}");
        let floating = crate::watertight::check_floating_fragments(&harbour_plan, &volume);
        assert!(
            floating.is_empty(),
            "harbour without shipyard floating:\n{}",
            floating.join("\n")
        );
        const { assert!(!PLACE_SHIPYARD) };
    }

    #[test]
    fn round34_wayside_headliners() {
        use pumpkin_data::Block;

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
        let inn = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::RoadsideInn)
            .expect("coaching inn");
        assert!(
            plan.lots
                .iter()
                .any(|lot| { lot.kind == BuildingKind::Tavern && inn.rect.intersects(lot.rect) }),
            "inn tavern"
        );
        assert!(
            plan.lots
                .iter()
                .any(|lot| { lot.kind == BuildingKind::Barn && inn.rect.intersects(lot.rect) }),
            "inn stables"
        );
        assert!(
            (inn.rect.min_x..=inn.rect.max_x).any(|x| {
                (inn.rect.min_z..=inn.rect.max_z).any(|z| plan.occ.kind(x, z) == CellKind::Well)
            }),
            "inn well"
        );
        let camp = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::CharcoalCamp)
            .expect("charcoal camp");
        let huts = plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Cottage && camp.rect.intersects(lot.rect))
            .count();
        assert!(huts >= 1, "charcoal huts {huts}");
        assert!(
            plan.scenes.iter().any(|s| s.kind == SceneKind::Watchtower),
            "watchtower"
        );
        let volume = crate::stamp::fill_volume(&plan);
        let mut signs = 0;
        let mut inn_beds = 0;
        let mut inn_kegs = 0;
        let mut loft_hay = 0;
        let mut clamp_fires = 0;
        let mut tower_fires = 0;
        for z in inn.rect.min_z..=inn.rect.max_z {
            for x in inn.rect.min_x..=inn.rect.max_x {
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::OAK_HANGING_SIGN.id {
                        signs += 1;
                    }
                    if id == Block::WHITE_BED.id {
                        inn_beds += 1;
                    }
                    if id == Block::BARREL.id {
                        inn_kegs += 1;
                    }
                }
            }
        }
        if let Some(barn) = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Barn && inn.rect.intersects(lot.rect))
        {
            let floor = plan
                .heights
                .mean(
                    barn.rect.min_x,
                    barn.rect.min_z,
                    barn.rect.max_x,
                    barn.rect.max_z,
                )
                .max(plan.heights.sea_level + 2);
            for z in barn.rect.min_z..=barn.rect.max_z {
                for x in barn.rect.min_x..=barn.rect.max_x {
                    if volume
                        .get(x, floor + 4, z)
                        .is_some_and(|s| Block::from_state_id(s.id).id == Block::HAY_BLOCK.id)
                    {
                        loft_hay += 1;
                    }
                }
            }
        }
        for z in camp.rect.min_z..=camp.rect.max_z {
            for x in camp.rect.min_x..=camp.rect.max_x {
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    if Block::from_state_id(state.id).id == Block::CAMPFIRE.id {
                        clamp_fires += 1;
                    }
                }
            }
        }
        if let Some(tower) = plan.scenes.iter().find(|s| s.kind == SceneKind::Watchtower) {
            for z in tower.rect.min_z..=tower.rect.max_z {
                for x in tower.rect.min_x..=tower.rect.max_x {
                    for y in volume.min_y..volume.min_y + volume.sy {
                        let Some(state) = volume.get(x, y, z) else {
                            continue;
                        };
                        if Block::from_state_id(state.id).id == Block::CAMPFIRE.id {
                            tower_fires += 1;
                        }
                    }
                }
            }
        }
        assert!(signs >= 1, "hanging sign {signs}");
        assert!(inn_beds >= 2, "inn rooms {inn_beds}");
        assert!(inn_kegs >= 4, "taproom kegs {inn_kegs}");
        assert!(loft_hay >= 1, "hay loft {loft_hay}");
        assert!(clamp_fires >= 1, "clamp smoke {clamp_fires}");
        assert!(tower_fires >= 1, "watchtower beacon {tower_fires}");
        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("Tavern")
                    || b.name.contains("Barn")
                    || b.name.contains("Cottage")
                    || b.name.contains("Watchtower")
            })
            .map(|b| b.name.clone())
            .collect();
        assert!(fails.is_empty(), "enclosed headliners: {fails:?}");
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        assert!(
            floating.is_empty(),
            "plains floating:\n{}",
            floating.join("\n")
        );

        let river = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 140,
        );
        let river_plan = build_plan(11, origin, river, PaletteKind::Oak);
        let toll = river_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::TollBridge)
            .expect("toll bridge");
        assert!(
            river_plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Watchtower && toll.rect.intersects(lot.rect)
            }),
            "toll gatehouse"
        );
        assert!(
            river_plan
                .lots
                .iter()
                .any(|lot| { lot.kind == BuildingKind::Cottage && toll.rect.intersects(lot.rect) }),
            "tollhouse"
        );
        let river_volume = crate::stamp::fill_volume(&river_plan);
        let river_float = crate::watertight::check_floating_fragments(&river_plan, &river_volume);
        assert!(
            river_float.is_empty(),
            "toll floating:\n{}",
            river_float.join("\n")
        );
        let river_check = crate::watertight::check_town(&river_plan, &river_volume);
        assert!(
            river_check
                .failures()
                .into_iter()
                .all(|b| !b.name.contains("Watchtower") && !b.name.contains("Cottage")),
            "toll buildings should stay watertight: {}",
            river_check.summary()
        );

        let water = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 40,
        );
        let harbour_plan = build_plan(3, origin, water, PaletteKind::Oak);
        assert!(
            harbour_plan
                .scenes
                .iter()
                .any(|s| s.kind == SceneKind::Watchtower),
            "headland watchtower on harbour"
        );
    }

    #[test]
    fn round35_tourney_quarry_chapel_inn_and_watchtower() {
        use pumpkin_data::Block;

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
        let tourney = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Tourney)
            .expect("tourney");
        let mut lists = 0;
        let mut stands = 0;
        let mut tents = 0;
        let mut armoury = 0;
        for z in tourney.rect.min_z..=tourney.rect.max_z {
            for x in tourney.rect.min_x..=tourney.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::TourneyList => lists += 1,
                    CellKind::TourneyStand => stands += 1,
                    CellKind::Tent => tents += 1,
                    CellKind::WarTent => armoury += 1,
                    _ => {}
                }
            }
        }
        assert!(lists >= 120, "jousting lists {lists}");
        assert!(stands >= 20, "stands and royal box {stands}");
        assert!(tents >= 60, "pavilions {tents}");
        assert!(armoury >= 8, "armoury tent {armoury}");
        let list_span = {
            let mut min_x = i32::MAX;
            let mut max_x = i32::MIN;
            let mut min_z = i32::MAX;
            let mut max_z = i32::MIN;
            for z in tourney.rect.min_z..=tourney.rect.max_z {
                for x in tourney.rect.min_x..=tourney.rect.max_x {
                    if plan.occ.kind(x, z) == CellKind::TourneyList {
                        min_x = min_x.min(x);
                        max_x = max_x.max(x);
                        min_z = min_z.min(z);
                        max_z = max_z.max(z);
                    }
                }
            }
            (max_x - min_x + 1).max(max_z - min_z + 1)
        };
        assert!(list_span >= 30, "tilt length {list_span}");

        let quarry = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Quarry)
            .expect("quarry");
        let mut cranes = 0;
        let mut stone = 0;
        let mut pit = 0;
        for z in quarry.rect.min_z..=quarry.rect.max_z {
            for x in quarry.rect.min_x..=quarry.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Crane => cranes += 1,
                    CellKind::CutStone => stone += 1,
                    CellKind::CampCourt => pit += 1,
                    _ => {}
                }
            }
        }
        let (qlo, qhi) = plan.heights.range(
            quarry.rect.min_x,
            quarry.rect.min_z,
            quarry.rect.max_x,
            quarry.rect.max_z,
        );
        assert!(qhi > qlo, "quarry on a slope {qlo}/{qhi}");
        assert!(cranes >= 8, "quarry cranes {cranes}");
        assert!(stone >= 8, "cut stone {stone}");
        assert!(pit >= 24, "stepped quarry pit {pit}");
        assert!(
            plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Blacksmith && quarry.rect.intersects(lot.rect)
            }),
            "mason's lodge"
        );
        assert!(
            plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Cottage && quarry.rect.intersects(lot.rect)
            }),
            "quarrymen's hut"
        );

        let chapel = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::PilgrimChapel)
            .expect("pilgrim chapel");
        let chapel_lot = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Chapel && chapel.rect.intersects(lot.rect))
            .expect("chapel nave");
        assert!(
            chapel_lot.rect.width() >= 9 && chapel_lot.rect.depth() >= 7,
            "chapel footprint {}x{}",
            chapel_lot.rect.width(),
            chapel_lot.rect.depth()
        );
        let mut graves = 0;
        for z in chapel.rect.min_z..=chapel.rect.max_z {
            for x in chapel.rect.min_x..=chapel.rect.max_x {
                if matches!(plan.occ.kind(x, z), CellKind::Grave | CellKind::Lychgate) {
                    graves += 1;
                }
            }
        }
        assert!(graves >= 6, "chapel graves {graves}");
        let mut yard_wall = 0;
        for z in chapel.rect.min_z..=chapel.rect.max_z {
            for x in chapel.rect.min_x..=chapel.rect.max_x {
                if plan.occ.kind(x, z) == CellKind::FieldWall {
                    yard_wall += 1;
                }
            }
        }
        assert!(yard_wall >= 8, "chapel graveyard wall {yard_wall}");

        let inn = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::RoadsideInn)
            .expect("coaching inn");
        assert!(
            plan.lots
                .iter()
                .any(|lot| lot.kind == BuildingKind::Tavern && inn.rect.intersects(lot.rect)),
            "inn tavern"
        );

        let tower = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Watchtower)
            .expect("inland watchtower");
        let lot = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Watchtower && tower.rect.intersects(lot.rect))
            .expect("inland watchtower lot");
        assert_eq!(lot.rect.width(), 7, "inland tower width");
        assert_eq!(lot.rect.depth(), 7, "inland tower depth");
        assert!(
            tower.rect.width() <= 20 && tower.rect.depth() <= 20,
            "inland tower plus hut, not a wide yard {}x{}",
            tower.rect.width(),
            tower.rect.depth()
        );
        assert!(
            plan.lots.iter().any(|hut| {
                hut.kind == BuildingKind::Cottage && tower.rect.intersects(hut.rect)
            }),
            "keeper's hut"
        );

        let volume = crate::stamp::fill_volume(&plan);
        let mut lecterns = 0;
        let mut pews = 0;
        let mut tilt = 0;
        let mut hitch = 0;
        let mut troughs = 0;
        for z in chapel.rect.min_z..=chapel.rect.max_z {
            for x in chapel.rect.min_x..=chapel.rect.max_x {
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::LECTERN.id {
                        lecterns += 1;
                    }
                    if id == Block::OAK_STAIRS.id || id == Block::RED_CARPET.id {
                        pews += 1;
                    }
                }
            }
        }
        for z in tourney.rect.min_z..=tourney.rect.max_z {
            for x in tourney.rect.min_x..=tourney.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::TourneyList {
                    continue;
                }
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::DARK_OAK_FENCE.id || id == Block::WHITE_WOOL.id {
                        tilt += 1;
                    }
                }
            }
        }
        for z in inn.rect.min_z..=inn.rect.max_z {
            for x in inn.rect.min_x..=inn.rect.max_x {
                if !matches!(plan.occ.kind(x, z), CellKind::Plaza | CellKind::Well) {
                    continue;
                }
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::OAK_FENCE.id {
                        hitch += 1;
                    }
                    if id == Block::CAULDRON.id {
                        troughs += 1;
                    }
                }
            }
        }
        assert!(lecterns >= 1, "chapel lectern {lecterns}");
        assert!(pews >= 4, "chapel pews {pews}");
        assert!(tilt >= 30, "tilt barrier {tilt}");
        assert!(hitch >= 4, "inn hitching {hitch}");
        assert!(hitch <= 24, "inn hitching should be a short rail {hitch}");
        assert!(troughs >= 1, "inn trough {troughs}");

        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("Chapel")
                    || b.name.contains("Tavern")
                    || b.name.contains("Cottage")
                    || b.name.contains("Watchtower")
                    || b.name.contains("Blacksmith")
            })
            .map(|b| b.name.clone())
            .collect();
        assert!(fails.is_empty(), "enclosed round 35 pieces: {fails:?}");
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        assert!(
            floating.is_empty(),
            "plains floating:\n{}",
            floating.join("\n")
        );
        const { assert!(!PLACE_SHIPYARD) };

        let water = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 40,
        );
        let harbour_plan = build_plan(3, origin, water, PaletteKind::Oak);
        if let Some(tower) = harbour_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Watchtower)
        {
            let lot = harbour_plan
                .lots
                .iter()
                .find(|lot| lot.kind == BuildingKind::Watchtower && tower.rect.intersects(lot.rect))
                .expect("headland tower lot");
            assert!(
                lot.rect.width() >= 7 && lot.rect.depth() >= 7,
                "headland tower {}x{}",
                lot.rect.width(),
                lot.rect.depth()
            );
            if lot.rect.width() > 7 {
                assert!(
                    lot.rect.width() >= 9,
                    "wide headland lot {}",
                    lot.rect.width()
                );
            }
        }
    }

    #[test]
    fn round36_quarry_watchtower_harbour() {
        use pumpkin_data::Block;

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
        let quarry = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Quarry)
            .expect("quarry");
        let mut cranes = 0;
        let mut stone = 0;
        let mut pit = 0;
        let mut spoil = 0;
        let mut crane_min_x = i32::MAX;
        let mut crane_max_x = i32::MIN;
        let mut crane_min_z = i32::MAX;
        let mut crane_max_z = i32::MIN;
        for z in quarry.rect.min_z..=quarry.rect.max_z {
            for x in quarry.rect.min_x..=quarry.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Crane => {
                        cranes += 1;
                        crane_min_x = crane_min_x.min(x);
                        crane_max_x = crane_max_x.max(x);
                        crane_min_z = crane_min_z.min(z);
                        crane_max_z = crane_max_z.max(z);
                    }
                    CellKind::CutStone => stone += 1,
                    CellKind::CampCourt => pit += 1,
                    CellKind::MineSpoil => spoil += 1,
                    _ => {}
                }
            }
        }
        let boom_span = (crane_max_x - crane_min_x + 1).max(crane_max_z - crane_min_z + 1);
        assert!(cranes >= 16, "quarry crane occupancy {cranes}");
        assert!(boom_span >= 8, "jib boom span {boom_span}");
        assert!(stone >= 8, "cut stone {stone}");
        assert!(pit >= 40, "stepped quarry pit {pit}");
        assert!(spoil >= 16, "spoil heaps {spoil}");
        let (qlo, qhi) = plan.heights.range(
            quarry.rect.min_x,
            quarry.rect.min_z,
            quarry.rect.max_x,
            quarry.rect.max_z,
        );
        assert!(qhi > qlo, "quarry on a slope {qlo}/{qhi}");
        assert!(
            plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Blacksmith && quarry.rect.intersects(lot.rect)
            }),
            "mason's lodge"
        );
        assert!(
            plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Cottage && quarry.rect.intersects(lot.rect)
            }),
            "quarrymen's hut"
        );

        let tower = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Watchtower)
            .expect("inland watchtower");
        let lot = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Watchtower && tower.rect.intersects(lot.rect))
            .expect("inland watchtower lot");
        assert_eq!(lot.rect.width(), 7, "inland tower width");
        assert_eq!(lot.rect.depth(), 7, "inland tower depth");
        let hut = plan
            .lots
            .iter()
            .find(|hut| hut.kind == BuildingKind::Cottage && tower.rect.intersects(hut.rect));
        assert!(hut.is_some(), "keeper's hut must place inland");

        let volume = crate::stamp::fill_volume(&plan);
        let mut stairs = 0;
        let mut beds = 0;
        let mut chests = 0;
        let mut campfires = 0;
        let mut logs = 0;
        let mut fences = 0;
        let mut ashlars = 0;
        for z in lot.rect.min_z..=lot.rect.max_z {
            for x in lot.rect.min_x..=lot.rect.max_x {
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::OAK_STAIRS.id {
                        stairs += 1;
                    }
                    if id == Block::WHITE_BED.id {
                        beds += 1;
                    }
                    if id == Block::CHEST.id {
                        chests += 1;
                    }
                    if id == Block::CAMPFIRE.id {
                        campfires += 1;
                    }
                }
            }
        }
        for z in quarry.rect.min_z..=quarry.rect.max_z {
            for x in quarry.rect.min_x..=quarry.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::Crane {
                    continue;
                }
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::OAK_LOG.id {
                        logs += 1;
                    }
                    if id == Block::OAK_FENCE.id {
                        fences += 1;
                    }
                    if id == Block::STONE_BRICKS.id || id == Block::MOSSY_STONE_BRICKS.id {
                        ashlars += 1;
                    }
                }
            }
        }
        assert!(stairs >= 8, "watchtower spiral stairs {stairs}");
        assert!(beds >= 1, "watchtower bunk {beds}");
        assert!(chests >= 1, "watchtower stores {chests}");
        assert!(campfires >= 1, "watchtower beacon {campfires}");
        assert!(logs >= 20, "quarry jib timber {logs}");
        assert!(fences >= 8, "quarry hoist rope {fences}");
        assert!(ashlars >= 1, "hanging ashlar {ashlars}");

        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("Watchtower")
                    || b.name.contains("Cottage")
                    || b.name.contains("Blacksmith")
            })
            .map(|b| b.name.clone())
            .collect();
        assert!(fails.is_empty(), "enclosed round 36 pieces: {fails:?}");
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        assert!(
            floating.is_empty(),
            "plains floating:\n{}",
            floating.join("\n")
        );

        let water = HeightGrid::synthetic_river(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            8,
            origin.z + 40,
        );
        let harbour_plan = build_plan(3, origin, water, PaletteKind::Oak);
        let harbour = harbour_plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::Harbour)
            .expect("harbour town");
        let mut quay = 0;
        let mut crane = 0;
        let mut boat = 0;
        let mut light = 0;
        for z in harbour_plan.bounds.min_z..=harbour_plan.bounds.max_z {
            for x in harbour_plan.bounds.min_x..=harbour_plan.bounds.max_x {
                match harbour_plan.occ.kind(x, z) {
                    CellKind::Quay if harbour.rect.inflate(16).contains(x, z) => quay += 1,
                    CellKind::Crane if harbour.rect.inflate(16).contains(x, z) => crane += 1,
                    CellKind::Boat | CellKind::Ship if harbour.rect.inflate(24).contains(x, z) => {
                        boat += 1;
                    }
                    CellKind::Lighthouse => light += 1,
                    _ => {}
                }
            }
        }
        assert!(quay >= 16, "shoreline quay {quay}");
        assert!(crane >= 16, "harbour jib cranes {crane}");
        assert!(boat >= 8, "moored boats {boat}");
        assert!(light >= 4, "lighthouse {light}");
        let near_quay = |lot: &Lot| {
            lot.rect.inflate(6).min_x <= harbour_plan.bounds.max_x
                && (lot.rect.min_x.saturating_sub(6)..=lot.rect.max_x + 6).any(|x| {
                    (lot.rect.min_z.saturating_sub(6)..=lot.rect.max_z + 6).any(|z| {
                        matches!(
                            harbour_plan.occ.kind(x, z),
                            CellKind::Quay | CellKind::Dock | CellKind::Crane
                        )
                    })
                })
        };
        let huts = harbour_plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Cottage && near_quay(lot))
            .count();
        let sheds = harbour_plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Barn)
            .count();
        assert!(huts >= 1, "fishing huts / harbourmaster {huts}");
        assert!(sheds >= 1, "warehouses {sheds}");
        let harbour_volume = crate::stamp::fill_volume(&harbour_plan);
        let mut jib = 0;
        let mut rope = 0;
        for z in harbour.rect.min_z..=harbour.rect.max_z {
            for x in harbour.rect.min_x..=harbour.rect.max_x {
                if harbour_plan.occ.kind(x, z) != CellKind::Crane {
                    continue;
                }
                for y in harbour_volume.min_y..harbour_volume.min_y + harbour_volume.sy {
                    let Some(state) = harbour_volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::OAK_LOG.id {
                        jib += 1;
                    }
                    if id == Block::OAK_FENCE.id {
                        rope += 1;
                    }
                }
            }
        }
        assert!(jib >= 16, "harbour timber jib {jib}");
        assert!(rope >= 4, "harbour hoist {rope}");
        let harbour_float =
            crate::watertight::check_floating_fragments(&harbour_plan, &harbour_volume);
        assert!(
            harbour_float.is_empty(),
            "harbour floating:\n{}",
            harbour_float.join("\n")
        );
        let harbour_check = crate::watertight::check_town(&harbour_plan, &harbour_volume);
        assert!(
            harbour_check.ok()
                || harbour_check
                    .failures()
                    .into_iter()
                    .all(|b| !b.name.contains("Cottage")
                        && !b.name.contains("Barn")
                        && !b.name.contains("Watchtower")),
            "harbour buildings: {}",
            harbour_check.summary()
        );
    }

    #[test]
    fn round37_pillager_stronghold_and_ruined_castle() {
        use pumpkin_data::Block;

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
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        let hold = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::PillagerStronghold)
            .expect("pillager stronghold");
        assert!(
            hold.rect.width() >= 56 && hold.rect.depth() >= 48,
            "stronghold {}x{}",
            hold.rect.width(),
            hold.rect.depth()
        );
        let mut palisade = 0;
        let mut tents = 0;
        let mut war = 0;
        let mut cage = 0;
        let mut treb = 0;
        let mut ram = 0;
        let mut loot = 0;
        let mut posts = 0;
        for z in hold.rect.min_z..=hold.rect.max_z {
            for x in hold.rect.min_x..=hold.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Palisade => palisade += 1,
                    CellKind::Tent => tents += 1,
                    CellKind::WarTent => war += 1,
                    CellKind::Cage => cage += 1,
                    CellKind::SiegeTreb => treb += 1,
                    CellKind::SiegeRam => ram += 1,
                    CellKind::LootPile => loot += 1,
                    CellKind::WatchPost => posts += 1,
                    _ => {}
                }
            }
        }
        assert!(palisade >= 40, "stronghold palisade {palisade}");
        assert!(tents >= 16, "stronghold tents {tents}");
        assert!(war >= 8, "war tent {war}");
        assert!(cage >= 8, "dungeon cage {cage}");
        assert!(treb >= 6, "ballista frame {treb}");
        assert!(ram >= 6, "ram frame {ram}");
        assert!(loot >= 1, "loot {loot}");
        assert!(posts >= 8, "watch posts {posts}");
        assert!(
            plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Watchtower && hold.rect.intersects(lot.rect)
            }),
            "war tower"
        );
        assert!(
            plan.lots.iter().any(|lot| {
                lot.kind == BuildingKind::Blacksmith && hold.rect.intersects(lot.rect)
            }),
            "forge"
        );
        let info = TownInfo::from_plan(&plan);
        assert!(
            info.spawns
                .iter()
                .any(|s| { s.role == SpawnRole::PillagerSpawn && hold.rect.contains(s.x, s.z) }),
            "stronghold pillager spawn"
        );
        assert!(
            info.spawns
                .iter()
                .any(|s| { s.role == SpawnRole::PillagerRally && hold.rect.contains(s.x, s.z) }),
            "stronghold rally"
        );

        let ruin = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::RuinedCastle)
            .expect("ruined castle");
        assert!(
            ruin.rect.width() >= 128 && ruin.rect.depth() >= 128,
            "ruined castle {}x{}",
            ruin.rect.width(),
            ruin.rect.depth()
        );
        let mut curtain = 0;
        let mut farm = 0;
        for z in ruin.rect.min_z..=ruin.rect.max_z {
            for x in ruin.rect.min_x..=ruin.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Ruin => curtain += 1,
                    CellKind::Farm | CellKind::FarmEdge => farm += 1,
                    _ => {}
                }
            }
        }
        assert!(curtain >= 200, "ruined curtain {curtain}");
        assert_eq!(farm, 0, "ruined courtyard still farmed {farm}");
        let keep = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Outpost && ruin.rect.intersects(lot.rect))
            .expect("intact keep");
        assert!(
            keep.rect.width() >= 20 && keep.rect.depth() >= 18,
            "keep mass {}x{}",
            keep.rect.width(),
            keep.rect.depth()
        );
        let layout = ruined_castle_layout(ruin.rect);
        let mut well = 0;
        let mut chapel = 0;
        let mut gate = 0;
        for z in ruin.rect.min_z..=ruin.rect.max_z {
            for x in ruin.rect.min_x..=ruin.rect.max_x {
                if plan.occ.kind(x, z) == CellKind::Well {
                    well += 1;
                }
                if layout.chapel.on_edge(x, z) && plan.occ.kind(x, z) == CellKind::Ruin {
                    chapel += 1;
                }
                if layout.gatehouse.contains(x, z) && plan.occ.kind(x, z) == CellKind::Ruin {
                    gate += 1;
                }
            }
        }
        assert!(well >= 8, "cracked well {well}");
        assert!(chapel >= 20, "chapel gables {chapel}");
        assert!(gate >= 40, "gatehouse {gate}");
        assert!(
            layout.towers.iter().any(|t| t.roofed) && layout.towers.iter().any(|t| t.split),
            "roofed and split towers"
        );
        let (lo, hi) = plan.heights.range(
            ruin.rect.min_x,
            ruin.rect.min_z,
            ruin.rect.max_x,
            ruin.rect.max_z,
        );
        assert!(hi > lo, "ruined castle follows terrain {lo}/{hi}");

        let volume = crate::stamp::fill_volume(&plan);
        let mut deepslate = 0;
        let mut banners = 0;
        let mut cobwebs = 0;
        let mut saplings = 0;
        let mut crypt = 0;
        let mut magma = 0;
        let mut anvil = 0;
        let mut tower_high = 0;
        let tower_lot = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Watchtower && hold.rect.intersects(lot.rect));
        let tower_floor = tower_lot.map(|lot| {
            plan.heights
                .mean(
                    lot.rect.min_x,
                    lot.rect.min_z,
                    lot.rect.max_x,
                    lot.rect.max_z,
                )
                .max(plan.heights.sea_level + 2)
        });
        for z in hold.rect.min_z..=hold.rect.max_z {
            for x in hold.rect.min_x..=hold.rect.max_x {
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::COBBLED_DEEPSLATE.id || id == Block::DEEPSLATE_BRICKS.id {
                        deepslate += 1;
                    }
                    if id == Block::BLACK_BANNER.id || id == Block::RED_BANNER.id {
                        banners += 1;
                    }
                    if id == Block::MAGMA_BLOCK.id {
                        magma += 1;
                    }
                    if id == Block::ANVIL.id {
                        anvil += 1;
                    }
                    if tower_lot.is_some_and(|lot| lot.rect.contains(x, z))
                        && tower_floor.is_some_and(|floor| y >= floor + 22)
                        && !state.is_air()
                    {
                        tower_high += 1;
                    }
                }
            }
        }
        let keep_lot = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Outpost && ruin.rect.intersects(lot.rect));
        for z in ruin.rect.min_z..=ruin.rect.max_z {
            for x in ruin.rect.min_x..=ruin.rect.max_x {
                let ground = plan.heights.height(x, z) - 1;
                for y in ground - 8..=ground + 14 {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::COBWEB.id {
                        cobwebs += 1;
                    }
                    if id == Block::OAK_SAPLING.id {
                        saplings += 1;
                    }
                    if keep_lot.is_some_and(|lot| lot.rect.contains(x, z))
                        && (id == Block::DARK_OAK_SLAB.id
                            || id == Block::CHEST.id
                            || id == Block::IRON_BARS.id)
                        && y <= ground + 10
                    {
                        crypt += 1;
                    }
                }
            }
        }
        assert!(deepslate >= 20, "stronghold deepslate {deepslate}");
        assert!(banners >= 4, "stronghold banners {banners}");
        assert!(magma >= 1, "forge lava glow {magma}");
        assert!(anvil >= 1, "forge anvil {anvil}");
        assert!(tower_high >= 8, "war tower height {tower_high}");
        assert!(cobwebs >= 4, "ruin cobwebs {cobwebs}");
        assert!(saplings >= 2, "overgrown saplings {saplings}");
        assert!(crypt >= 2, "crypt coffins {crypt}");
        let keep_floor = keep_lot.map(|lot| crate::stamp::ridge_floor(&plan, lot.rect));
        let mut keep_high = 0;
        if let Some(lot) = keep_lot {
            for z in lot.rect.min_z..=lot.rect.max_z {
                for x in lot.rect.min_x..=lot.rect.max_x {
                    for y in volume.min_y..volume.min_y + volume.sy {
                        let Some(state) = volume.get(x, y, z) else {
                            continue;
                        };
                        if keep_floor.is_some_and(|floor| y >= floor + 20) && !state.is_air() {
                            keep_high += 1;
                        }
                    }
                }
            }
        }
        assert!(keep_high >= 8, "ruined keep height {keep_high}");

        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("stronghold-tent")
                    || b.name.contains("Watchtower")
                    || b.name.contains("Blacksmith")
                    || b.name.contains("Outpost")
            })
            .map(|b| {
                format!(
                    "{} leak={:?} float={} sky={} ridge={}",
                    b.name, b.leak, b.floating_roofs, b.sky_open, b.open_ridges
                )
            })
            .collect();
        assert!(fails.is_empty(), "enclosed round 37 pieces: {fails:?}");
        assert!(
            kinds.contains(&SceneKind::PillagerStronghold)
                && kinds.contains(&SceneKind::RuinedCastle),
            "missing round 37 scenes in {kinds:?}"
        );
    }

    #[test]
    fn default_pregen_places_round37_scenes() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::sync::Arc;

        let seed = 20_261_025u64;
        let boxed = get_world_gen(
            Seed(seed),
            Dimension::OVERWORLD,
            false,
            Vec::new(),
            String::new(),
        );
        let world_gen = Arc::from(boxed);
        crate::height::register_world_gen(Arc::clone(&world_gen));
        let plan = crate::plan::plan_for(seed, 0, 0, &world_gen);
        let kinds: Vec<_> = plan.scenes.iter().map(|s| s.kind).collect();
        assert!(
            kinds.contains(&SceneKind::PillagerStronghold),
            "pillager stronghold missing on default pregen: {kinds:?}"
        );
        let ruin = plan
            .scenes
            .iter()
            .find(|s| s.kind == SceneKind::RuinedCastle)
            .unwrap_or_else(|| panic!("ruined castle missing on default pregen: {kinds:?}"));
        assert!(
            ruin.rect.width() >= 128 && ruin.rect.depth() >= 128,
            "ruined castle {}x{}",
            ruin.rect.width(),
            ruin.rect.depth()
        );
        let mut crop = 0;
        for z in ruin.rect.min_z..=ruin.rect.max_z {
            for x in ruin.rect.min_x..=ruin.rect.max_x {
                if matches!(
                    plan.occ.kind(x, z),
                    CellKind::Farm
                        | CellKind::FarmEdge
                        | CellKind::Vine
                        | CellKind::Orchard
                        | CellKind::Pasture
                ) {
                    crop += 1;
                }
            }
        }
        assert_eq!(crop, 0, "ruined castle courtyard still cropped {crop}");
        let volume = crate::stamp::fill_volume(&plan);
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        let war: Vec<_> = floating
            .iter()
            .filter(|line| {
                line.contains("PillagerStronghold crop") || line.contains("RuinedCastle crop")
            })
            .cloned()
            .collect();
        assert!(
            war.is_empty(),
            "war-scene crop floating on default seed 0,0: {war:?}"
        );
        for scene in plan.scenes.iter().filter(|s| {
            matches!(
                s.kind,
                SceneKind::PillagerStronghold | SceneKind::RuinedCastle
            )
        }) {
            assert!(
                !windmill_hits(&plan.lots, scene.rect),
                "{:?} mill sail clips crop {:?}",
                scene.kind,
                scene.rect
            );
            let crop = scene.rect.inflate(WAR_SCENE_CROP);
            for other in &plan.scenes {
                if matches!(
                    other.kind,
                    SceneKind::Quarry | SceneKind::MillHamlet | SceneKind::RoadsideInn
                ) {
                    assert!(
                        !crop.intersects(other.rect),
                        "{:?} crop overlaps {:?} {:?}",
                        scene.kind,
                        other.kind,
                        other.rect
                    );
                }
            }
        }
    }

    #[test]
    fn round38_cathedral_city_and_varied_roofs() {
        use crate::buildings::HouseRoofKind;
        use pumpkin_data::Block;

        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            24,
            16,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let cities: Vec<_> = plan
            .scenes
            .iter()
            .filter(|s| s.kind == SceneKind::CathedralCity)
            .collect();
        assert!(
            cities.len() <= 1,
            "at most one cathedral city, got {}",
            cities.len()
        );
        let city = *cities.first().unwrap_or_else(|| {
            panic!(
                "cathedral city missing in {:?}",
                plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
            )
        });
        assert!(
            city.rect.width() >= 52 && city.rect.depth() >= 44,
            "cathedral city {}x{}",
            city.rect.width(),
            city.rect.depth()
        );
        let mut wall = 0;
        let mut road = 0;
        let mut nave = 0;
        let mut transept = 0;
        let mut choir = 0;
        let mut tower = 0;
        let mut buttress = 0;
        let mut well = 0;
        for z in city.rect.min_z..=city.rect.max_z {
            for x in city.rect.min_x..=city.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::TownWall | CellKind::TownTower => wall += 1,
                    CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
                    | CellKind::TownGate => road += 1,
                    CellKind::CathedralNave => nave += 1,
                    CellKind::CathedralTransept => transept += 1,
                    CellKind::CathedralChoir => choir += 1,
                    CellKind::CathedralTower => tower += 1,
                    CellKind::CathedralButtress => buttress += 1,
                    CellKind::Well | CellKind::Fountain => well += 1,
                    _ => {}
                }
            }
        }
        assert!(wall >= 80, "city curtain {wall}");
        assert!(road >= 40, "walkable streets {road}");
        assert!(nave >= 40, "nave {nave}");
        assert!(transept >= 8, "transept {transept}");
        assert!(choir >= 8, "apse/choir {choir}");
        assert!(tower >= 4, "bell tower {tower}");
        assert!(buttress >= 4, "buttresses {buttress}");
        assert!(well >= 1, "market well {well}");
        let guilds = plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::TownHall && city.rect.intersects(lot.rect))
            .count();
        assert!(guilds >= 1, "guild halls {guilds}");
        let houses = plan
            .lots
            .iter()
            .filter(|lot| {
                matches!(
                    lot.kind,
                    BuildingKind::Townhouse
                        | BuildingKind::Timber
                        | BuildingKind::Cottage
                        | BuildingKind::Tavern
                ) && city.rect.intersects(lot.rect)
            })
            .count();
        assert!(houses >= 4, "city houses {houses}");

        let roofs: Vec<_> = plan
            .lots
            .iter()
            .filter(|lot| lot.kind.varies_roof())
            .map(|lot| lot.roof_kind(false))
            .collect();
        assert!(
            roofs.contains(&HouseRoofKind::Gable)
                && roofs.contains(&HouseRoofKind::Hip)
                && roofs.contains(&HouseRoofKind::CrossGable),
            "expected gable, hip and cross-gable among {roofs:?}"
        );
        assert!(
            plan.lots.iter().any(|lot| lot.has_dormers(false)),
            "expected dormers on some lots"
        );

        let volume = crate::stamp::fill_volume(&plan);
        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| {
                b.name.contains("cathedral")
                    || b.name.contains("Townhouse")
                    || b.name.contains("Timber")
                    || b.name.contains("Cottage")
                    || b.name.contains("Tavern")
                    || b.name.contains("TownHall")
            })
            .map(|b| {
                format!(
                    "{} leak={:?} float={} sky={} ridge={} wall={} unsupported={}",
                    b.name,
                    b.leak,
                    b.floating_roofs,
                    b.sky_open,
                    b.open_ridges,
                    b.wall_roof_gaps,
                    b.unsupported
                )
            })
            .collect();
        assert!(fails.is_empty(), "enclosed round 38 pieces: {fails:?}");

        let mut panes = 0;
        let mut pews = 0;
        let mut lanterns = 0;
        let mut stone = 0;
        let mut cobble = 0;
        let mut andesite = 0;
        let mut tuff = 0;
        for z in city.rect.min_z..=city.rect.max_z {
            for x in city.rect.min_x..=city.rect.max_x {
                for y in volume.min_y..volume.min_y + volume.sy {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::PURPLE_STAINED_GLASS_PANE.id
                        || id == Block::YELLOW_STAINED_GLASS_PANE.id
                        || id == Block::PURPLE_STAINED_GLASS.id
                        || id == Block::YELLOW_STAINED_GLASS.id
                    {
                        panes += 1;
                    }
                    if id == Block::OAK_STAIRS.id {
                        pews += 1;
                    }
                    if id == Block::LANTERN.id {
                        lanterns += 1;
                    }
                    if id == Block::STONE.id {
                        stone += 1;
                    }
                    if id == Block::COBBLESTONE.id {
                        cobble += 1;
                    }
                    if id == Block::ANDESITE.id {
                        andesite += 1;
                    }
                    if id == Block::TUFF.id {
                        tuff += 1;
                    }
                }
            }
        }
        assert!(panes >= 8, "stained glass {panes}");
        assert!(pews >= 8, "pews {pews}");
        assert!(lanterns >= 4, "chandeliers/lanterns {lanterns}");
        assert!(
            stone >= 4 && cobble >= 4 && andesite >= 4,
            "mixed stone stone={stone} cobble={cobble} andesite={andesite} tuff={tuff}"
        );

        let walk = crate::roads::check_plan_roads(&plan);
        assert!(
            walk.local_ok(),
            "cathedral city walk-test {}",
            walk.summary()
        );

        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        assert!(
            floating.is_empty(),
            "cathedral city floating fragments:\n{}",
            floating.join("\n")
        );
        let unsupported: Vec<_> = check
            .buildings
            .iter()
            .filter(|b| b.unsupported > 0)
            .map(|b| format!("{} unsupported={}", b.name, b.unsupported))
            .collect();
        assert!(
            unsupported.is_empty(),
            "unsupported house parts: {}",
            unsupported.join("; ")
        );

        let (lo, hi) = plan.heights.range(
            city.rect.min_x,
            city.rect.min_z,
            city.rect.max_x,
            city.rect.max_z,
        );
        let mut road_y = Vec::new();
        for z in city.rect.min_z..=city.rect.max_z {
            for x in city.rect.min_x..=city.rect.max_x {
                if !plan.occ.kind(x, z).is_road_surface() {
                    continue;
                }
                let ground = plan.heights.height(x, z);
                if let Some((top, _)) = volume.top(x, z) {
                    for y in volume.min_y..=top.min(ground + 3) {
                        let Some(state) = volume.get(x, y, z) else {
                            continue;
                        };
                        let id = Block::from_state_id(state.id).id;
                        if id == Block::DIRT_PATH.id
                            || id == Block::GRAVEL.id
                            || id == Block::COBBLESTONE.id
                        {
                            road_y.push(y);
                            break;
                        }
                    }
                }
            }
        }
        if hi - lo >= 4 && road_y.len() >= 8 {
            let min_y = *road_y.iter().min().unwrap_or(&0);
            let max_y = *road_y.iter().max().unwrap_or(&0);
            assert!(
                max_y - min_y >= 2,
                "cathedral city roads should terrace with terrain lo={lo} hi={hi} road={min_y}..{max_y}"
            );
        }
        let mut wall_top = Vec::new();
        for z in city.rect.min_z..=city.rect.max_z {
            for x in city.rect.min_x..=city.rect.max_x {
                if !matches!(
                    plan.occ.kind(x, z),
                    CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                ) {
                    continue;
                }
                if let Some((top, _)) = volume.top(x, z) {
                    wall_top.push(top);
                }
            }
        }
        if hi - lo >= 6 && wall_top.len() >= 8 {
            let min_y = *wall_top.iter().min().unwrap_or(&0);
            let max_y = *wall_top.iter().max().unwrap_or(&0);
            assert!(
                max_y - min_y >= 2,
                "cathedral city curtain should step with terrain lo={lo} hi={hi} wall={min_y}..{max_y}"
            );
        }
    }

    #[test]
    fn round39_mountain_fortress_mine_and_switchback() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            24,
            16,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let fortress = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::MountainFortress)
            .unwrap_or_else(|| {
                panic!(
                    "mountain fortress missing in {:?}",
                    plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
                )
            });
        assert!(
            fortress.rect.width() >= 128 && fortress.rect.depth() >= 128,
            "fortress footprint {}x{}",
            fortress.rect.width(),
            fortress.rect.depth()
        );
        assert!(
            plan.scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::Mine),
            "working mine scene"
        );
        let mut wall = 0;
        let mut keep = 0;
        let mut hall = 0;
        let mut chapel = 0;
        let mut kitchen = 0;
        let mut barracks = 0;
        let mut armoury = 0;
        let mut gate = 0;
        let mut barbican = 0;
        let mut tower = 0;
        let mut flag = 0;
        let mut adit = 0;
        let mut rail = 0;
        let mut spoil = 0;
        let mut crane = 0;
        let mut road = 0;
        for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
            for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::FortressWall => wall += 1,
                    CellKind::FortressKeep => keep += 1,
                    CellKind::FortressHall => hall += 1,
                    CellKind::FortressChapel => chapel += 1,
                    CellKind::FortressKitchen => kitchen += 1,
                    CellKind::FortressBarracks => barracks += 1,
                    CellKind::FortressArmoury => armoury += 1,
                    CellKind::FortressGate => gate += 1,
                    CellKind::FortressBarbican => barbican += 1,
                    CellKind::FortressTower => tower += 1,
                    CellKind::FlagPlinth if fortress.rect.contains(x, z) => flag += 1,
                    CellKind::MineAdit => adit += 1,
                    CellKind::MineRail => rail += 1,
                    CellKind::MineSpoil => spoil += 1,
                    CellKind::Crane if fortress.rect.inflate(32).contains(x, z) => crane += 1,
                    CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW
                        if fortress.rect.inflate(64).contains(x, z) =>
                    {
                        road += 1;
                    }
                    _ => {}
                }
            }
        }
        assert!(wall >= 80, "ridge curtain {wall}");
        assert!(keep >= 40, "keep {keep}");
        assert!(hall >= 40, "great hall {hall}");
        assert!(chapel >= 20, "chapel {chapel}");
        assert!(kitchen >= 16, "kitchen {kitchen}");
        assert!(barracks >= 20, "barracks {barracks}");
        assert!(armoury >= 16, "armoury {armoury}");
        assert!(gate >= 6, "gatehouse {gate}");
        assert!(barbican >= 8, "barbican {barbican}");
        assert!(tower >= 24, "towers {tower}");
        assert!(flag >= 1, "keep flag plinth {flag}");
        assert!(adit >= 8, "mine adit {adit}");
        assert!(rail >= 6, "mine rail {rail}");
        assert!(spoil >= 8, "spoil {spoil}");
        assert!(crane >= 4, "mine crane {crane}");
        assert!(road >= 20, "switchback {road}");
        let info = TownInfo::from_plan(&plan);
        assert!(
            info.spawns
                .iter()
                .any(|s| s.role == SpawnRole::GuardPost && fortress.rect.contains(s.x, s.z)),
            "fortress guard posts"
        );
        assert!(
            info.spawns
                .iter()
                .any(|s| s.role == SpawnRole::Flag && fortress.rect.contains(s.x, s.z)),
            "fortress flag spawn"
        );
        let volume = crate::stamp::fill_volume(&plan);
        let check = crate::watertight::check_town(&plan, &volume);
        let fails: Vec<_> = check
            .failures()
            .into_iter()
            .filter(|b| b.name.contains("fortress"))
            .map(|b| {
                format!(
                    "{} leak={:?} float={} sky={} ridge={}",
                    b.name, b.leak, b.floating_roofs, b.sky_open, b.open_ridges
                )
            })
            .collect();
        assert!(fails.is_empty(), "enclosed fortress rooms: {fails:?}");
        let floating = crate::watertight::check_floating_fragments(&plan, &volume);
        let fortress_float: Vec<_> = floating
            .iter()
            .filter(|line| line.contains("fortress") || line.contains("MountainFortress"))
            .collect();
        assert!(
            fortress_float.is_empty(),
            "floating fortress parts: {fortress_float:?}"
        );
        let walk = crate::roads::check_plan_roads(&plan);
        assert!(
            walk.local_ok(),
            "fortress switchback should stay on the road network: {}",
            walk.render()
        );
        let mine_walk =
            crate::stamp::check_fortress_mine(&plan, &volume).expect("fortress mine walk-test");
        assert!(
            mine_walk.ok(),
            "mine adit/tunnels should be walkable and lit: cells={} reach={} unreach={} lights={} dark={}",
            mine_walk.cells,
            mine_walk.reachable,
            mine_walk.unreachable,
            mine_walk.lights,
            mine_walk.dark
        );
        crate::stamp::check_fortress_terrain(&plan, &volume)
            .expect("bailey terraces and wall foundations");
        let court =
            crate::stamp::fortress_court_heights(&plan, &volume).expect("synthetic court heights");
        assert!(
            court.natural > court.paved,
            "bailey should be grass with lanes, not a paved deck paved={} natural={}",
            court.paved,
            court.natural
        );
        assert!(
            court.paved >= 16,
            "3-wide lanes and gate yard should exist paved={}",
            court.paved
        );
        let mine_line = format!(
            "synthetic_mine_cells={} reach={} unreach={} lights={} dark={}\n",
            mine_walk.cells,
            mine_walk.reachable,
            mine_walk.unreachable,
            mine_walk.lights,
            mine_walk.dark
        );
        for dir in crate::render::round39_artifact_dirs() {
            let _ = std::fs::write(dir.join("round39-mine-walk.txt"), &mine_line);
        }
        let (gx, gz) = crate::fortress::layout_for_plan(
            &plan,
            fortress.rect.center().0,
            fortress.rect.center().1,
        )
        .expect("layout")
        .gate;
        assert!(
            plan.strips_trees(gx, gz),
            "fortress gate should strip hanging Features trees"
        );
        for scene in &plan.scenes {
            if scene.kind == SceneKind::MountainFortress || scene.kind == SceneKind::Mine {
                continue;
            }
            if !settlement_scene(scene.kind) {
                continue;
            }
            assert!(
                !fortress.rect.inflate(16).intersects(scene.rect),
                "fortress settlement spacing vs {} {:?}",
                scene.kind.label(),
                scene.rect
            );
        }
        for dir in crate::render::round39_artifact_dirs() {
            crate::render::write_round39_renders(&plan, &volume, &dir, "round39-synth")
                .expect("round39 synthetic renders");
            let _ = std::fs::write(dir.join("round39-synth-court-heights.txt"), court.render());
        }
        let (lo, hi) = plan.heights.range(
            fortress.rect.min_x,
            fortress.rect.min_z,
            fortress.rect.max_x,
            fortress.rect.max_z,
        );
        let mut wall_top = Vec::new();
        for z in fortress.rect.min_z..=fortress.rect.max_z {
            for x in fortress.rect.min_x..=fortress.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::FortressWall {
                    continue;
                }
                if let Some((top, _)) = volume.top(x, z) {
                    wall_top.push(top);
                }
            }
        }
        if hi - lo >= 6 && wall_top.len() >= 8 {
            let min_y = *wall_top.iter().min().unwrap_or(&0);
            let max_y = *wall_top.iter().max().unwrap_or(&0);
            assert!(
                max_y - min_y >= 2,
                "fortress curtain should step with terrain lo={lo} hi={hi} wall={min_y}..{max_y}"
            );
        }
    }

    #[test]
    fn round39_seed_7_synthetic_also_places_fortress() {
        let origin = town_in_cell(7, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            78,
            24,
            16,
        );
        let plan = build_plan(7, origin, grid, PaletteKind::Oak);
        let fortress = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::MountainFortress)
            .unwrap_or_else(|| {
                panic!(
                    "mountain fortress missing on seed 7 synthetic: {:?}",
                    plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
                )
            });
        assert!(
            fortress.rect.width() >= 128 && fortress.rect.depth() >= 128,
            "seed 7 fortress {}x{}",
            fortress.rect.width(),
            fortress.rect.depth()
        );
        assert!(
            plan.scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::Mine),
            "seed 7 working mine"
        );
        let volume = crate::stamp::fill_volume(&plan);
        let mine_walk =
            crate::stamp::check_fortress_mine(&plan, &volume).expect("seed 7 mine walk-test");
        assert!(
            mine_walk.ok(),
            "seed 7 mine walk/light: cells={} reach={} unreach={} lights={} dark={}",
            mine_walk.cells,
            mine_walk.reachable,
            mine_walk.unreachable,
            mine_walk.lights,
            mine_walk.dark
        );
        crate::stamp::check_fortress_terrain(&plan, &volume).expect("seed 7 terrain");
        let walk = crate::roads::check_plan_roads(&plan);
        assert!(
            walk.local_ok(),
            "seed 7 fortress switchback: {}",
            walk.render()
        );
    }

    #[test]
    fn round40_bandit_war_camp() {
        use pumpkin_data::Block;

        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            40,
            80,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let camp = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::BanditWarCamp)
            .unwrap_or_else(|| {
                panic!(
                    "bandit war camp missing in {:?}",
                    plan.scenes.iter().map(|s| s.kind).collect::<Vec<_>>()
                )
            });
        assert!(
            plan.scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::BanditHideout),
            "war camp is extra to the hideout"
        );
        assert!(
            camp.rect.width() >= 28 && camp.rect.depth() >= 24,
            "war camp yard {}x{}",
            camp.rect.width(),
            camp.rect.depth()
        );
        let mut palisade = 0;
        let mut gate = 0;
        let mut tents = 0;
        let mut look = 0;
        let mut wagon = 0;
        let mut loot = 0;
        let mut fire = 0;
        let mut road = 0;
        let mut trench = 0;
        for z in camp.rect.min_z..=camp.rect.max_z {
            for x in camp.rect.min_x..=camp.rect.max_x {
                match plan.occ.kind(x, z) {
                    CellKind::Palisade | CellKind::PalisadeWalk => palisade += 1,
                    CellKind::PalisadeGate => gate += 1,
                    CellKind::Tent | CellKind::WarTent => tents += 1,
                    CellKind::WatchPost => look += 1,
                    CellKind::Wagon => wagon += 1,
                    CellKind::LootPile => loot += 1,
                    CellKind::CampCourt => fire += 1,
                    CellKind::Road
                    | CellKind::RoadStairN
                    | CellKind::RoadStairS
                    | CellKind::RoadStairE
                    | CellKind::RoadStairW => road += 1,
                    CellKind::SiegeTrench => trench += 1,
                    _ => {}
                }
            }
        }
        assert!(palisade >= 40, "staked palisade {palisade}");
        assert!(gate >= 2, "crude gate {gate}");
        assert!(tents >= 12, "enclosed tents {tents}");
        assert!(look >= 9, "lookout platform {look}");
        assert!(wagon >= 2, "stolen-goods cart {wagon}");
        assert!(loot >= 1, "loot pile {loot}");
        assert!(fire >= 8, "campfires {fire}");
        assert!(road >= 6, "forest track {road}");
        assert!(trench >= 8, "ravine cut {trench}");
        for scene in &plan.scenes {
            if scene.kind == SceneKind::BanditWarCamp || !settlement_scene(scene.kind) {
                continue;
            }
            assert!(
                !camp.rect.inflate(MIN_SETTLEMENT_GAP).intersects(scene.rect),
                "war camp spacing vs {} {:?}",
                scene.kind.label(),
                scene.rect
            );
        }
        assert!(
            poi_road_reaches_gate(&plan, SceneKind::BanditWarCamp),
            "forest track should join a town gate"
        );
        let walk = crate::roads::check_plan_roads(&plan);
        assert!(walk.local_ok(), "war camp roads: {}", walk.render());
        let volume = crate::stamp::fill_volume(&plan);
        let mut campfires = 0;
        let mut chests = 0;
        let mut wool = 0;
        for z in camp.rect.min_z..=camp.rect.max_z {
            for x in camp.rect.min_x..=camp.rect.max_x {
                let ground = plan.heights.height(x, z);
                for y in ground..=ground + 10 {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::CAMPFIRE.id {
                        campfires += 1;
                    }
                    if id == Block::CHEST.id || id == Block::BARREL.id {
                        chests += 1;
                    }
                    if id == Block::WHITE_WOOL.id
                        || id == Block::GRAY_WOOL.id
                        || id == Block::BLACK_WOOL.id
                        || id == Block::RED_WOOL.id
                    {
                        wool += 1;
                    }
                }
            }
        }
        assert!(campfires >= 1, "visible campfires {campfires}");
        assert!(chests >= 2, "stolen chests/barrels {chests}");
        assert!(wool >= 8, "enclosed tent canvas {wool}");
        let info = TownInfo::from_plan(&plan);
        assert!(
            info.spawns
                .iter()
                .any(|s| s.role == SpawnRole::GuardPost && camp.rect.contains(s.x, s.z)),
            "war camp guards visible to a joined client"
        );
        for dir in crate::render::round40_artifact_dirs() {
            crate::render::write_round40_renders(&plan, &volume, &dir, "round40")
                .expect("round40 renders");
        }
    }
}
