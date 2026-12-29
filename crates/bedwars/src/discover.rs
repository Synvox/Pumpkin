//! Auto-discover beds, forges, generators, shops, void Y, and lobby spawn.

use pumpkin_data::{Block, BlockStateId};
use rustc_hash::FxHashMap;

use crate::arena::{Arena, BlockPos3};
use crate::catalog::BwBlock;
use crate::map::{MapConfig, TeamSpot, Vec3};
use crate::team::TeamColor;

/// Scan an arena and fill missing `map.toml` fields from real Anvil geometry.
#[must_use]
pub fn discover(mut map: MapConfig, arena: &Arena) -> MapConfig {
    let mut beds: FxHashMap<TeamColor, BlockPos3> = FxHashMap::default();
    let mut wool_clusters: FxHashMap<TeamColor, Vec<BlockPos3>> = FxHashMap::default();
    let mut diamond = Vec::new();
    let mut emerald = Vec::new();
    let mut min_y = i32::MAX;

    for (pos, block) in &arena.original {
        min_y = min_y.min(pos.1);
        match *block {
            BwBlock::Bed(c) | BwBlock::BedHead(c) => {
                beds.entry(c).or_insert(*pos);
            }
            BwBlock::Wool(c) => wool_clusters.entry(c).or_default().push(*pos),
            BwBlock::DiamondBlock => diamond.push(*pos),
            BwBlock::EmeraldBlock => emerald.push(*pos),
            _ => {}
        }
    }

    if min_y != i32::MAX {
        map.void_y = min_y - 8;
    }
    if map.diamonds.is_empty() {
        map.diamonds = diamond.iter().map(pos_vec).collect();
    }
    if map.emeralds.is_empty() {
        map.emeralds = emerald.iter().map(pos_vec).collect();
    }

    for color in TeamColor::ALL {
        if let Some(bed) = beds.get(&color) {
            let spot = map_team_mut(&mut map, color);
            spot.bed = pos_vec(bed);
        } else if let Some(cluster) = wool_clusters.get(&color)
            && let Some(center) = centroid(cluster)
        {
            let spot = map_team_mut(&mut map, color);
            spot.spawn = pos_vec(&center);
            spot.bed = Vec3::new(
                f64::from(center.0),
                f64::from(center.1 + 1),
                f64::from(center.2 + 4),
            );
        }
    }

    snap_base_pads(&mut map, arena);
    map.lobby = snap_waiting_lobby(arena, map.lobby);
    map
}

/// Stand on the highest origin-column block (the glass roof), never inside the mid tower.
#[must_use]
pub fn snap_waiting_lobby(arena: &Arena, fallback: Vec3) -> Vec3 {
    let mut top_y: Option<i32> = None;
    let mut glass_y: Option<i32> = None;
    for (pos, block) in &arena.original {
        if pos.0.abs() > 1 || pos.2.abs() > 1 || block.is_air() {
            continue;
        }
        top_y = Some(top_y.map_or(pos.1, |y| y.max(pos.1)));
        if is_lobby_glass(*block) {
            glass_y = Some(glass_y.map_or(pos.1, |y| y.max(pos.1)));
        }
    }
    let floor = match (glass_y, top_y) {
        (Some(glass), Some(top)) if top - glass <= 8 => glass,
        (_, Some(top)) => top,
        _ => return fallback,
    };
    standing_vec(0, floor + 1, 0)
}

#[must_use]
fn is_lobby_glass(block: BwBlock) -> bool {
    match block {
        BwBlock::Glass(_) => true,
        BwBlock::Map(id) => {
            let name = Block::from_state_id(BlockStateId::new_or_air(id)).name;
            name.contains("glass") && !name.contains("pane")
        }
        _ => false,
    }
}

/// Place spawn, forge, shop, and upgrades on the real island geometry.
pub fn snap_base_pads(map: &mut MapConfig, arena: &Arena) {
    for color in TeamColor::ALL {
        let bed = map.team(color).bed.block();
        let spawn = snap_spawn(arena, bed);
        let forge = snap_forge(arena, bed, spawn);
        let (shop, upgrades) = snap_shop_pads(arena, spawn, forge, bed);
        let spot = map_team_mut(map, color);
        spot.spawn = spawn;
        spot.forge = forge;
        spot.shop = shop;
        spot.upgrades = upgrades;
    }
}

/// Hypixel WDL captures often omit diamond/emerald pads and keep a lobby roof.
/// Snap gens onto the playable island layer (bed Y), and stamp a pad if the column is void.
pub fn snap_shared_gens(map: &mut MapConfig, arena: &mut Arena) {
    let playable = playable_y(map);
    for d in &mut map.diamonds {
        *d = snap_or_pad(arena, *d, playable, BwBlock::DiamondBlock);
    }
    for e in &mut map.emeralds {
        *e = snap_or_pad(arena, *e, playable, BwBlock::EmeraldBlock);
    }
}

/// Solid floor, passable feet and head (air, carpet, tripwire hook, sign), not a 1-wide hole.
#[must_use]
pub fn is_standing_pad(arena: &Arena, x: i32, y: i32, z: i32) -> bool {
    if !arena.solid((x, y - 1, z)) {
        return false;
    }
    if !is_passable_cover(arena.get((x, y, z))) || !is_passable_cover(arena.get((x, y + 1, z))) {
        return false;
    }
    if arena.get((x, y - 1, z)).is_bed() {
        return false;
    }
    [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .iter()
        .any(|(dx, dz)| is_passable_cover(arena.get((x + dx, y, z + dz))))
}

/// Air or a non-solid covering you can stand in (carpet, slab, sign, and similar).
fn is_passable_cover(block: BwBlock) -> bool {
    if block.is_air() {
        return true;
    }
    let id = match block {
        BwBlock::Map(id) => BlockStateId::new_or_air(id),
        other => {
            let Some(named) = Block::from_name(other.modern_name()) else {
                return false;
            };
            named.default_state.id
        }
    };
    let state = id.to_state();
    !state.is_full_cube() && !state.is_suffocating()
}

/// Feet of a standing NPC or player at this world position.
#[must_use]
pub fn standing_vec(x: i32, y: i32, z: i32) -> Vec3 {
    Vec3::new(f64::from(x) + 0.5, f64::from(y), f64::from(z) + 0.5)
}

fn snap_spawn(arena: &Arena, bed: BlockPos3) -> Vec3 {
    let inward = inward_xz(bed);
    let by = bed.1 + 1;
    let mut best = None;
    let mut best_score = i32::MIN;
    for r in 1i32..=8 {
        for dx in -r..=r {
            for dz in -r..=r {
                if dx.abs() != r && dz.abs() != r {
                    continue;
                }
                let x = bed.0 + dx;
                let z = bed.2 + dz;
                for y in (by - 2)..=(by + 3) {
                    if !is_standing_pad(arena, x, y, z) {
                        continue;
                    }
                    let along = dx * inward.0 + dz * inward.1;
                    let score = along * 8 - (dx.abs() + dz.abs()) - (y - by).abs();
                    if score > best_score {
                        best_score = score;
                        best = Some((x, y, z));
                    }
                }
            }
        }
    }
    best.map(|(x, y, z)| standing_vec(x, y, z))
        .unwrap_or_else(|| standing_vec(bed.0, bed.1 + 1, bed.2))
}

fn snap_forge(arena: &Arena, bed: BlockPos3, spawn: Vec3) -> Vec3 {
    let inward = inward_xz(bed);
    let spawn_b = spawn.block();
    let mut markers = Vec::new();
    for (pos, block) in &arena.original {
        if !is_forge_marker(*block) {
            continue;
        }
        let dx = pos.0 - bed.0;
        let dz = pos.2 - bed.2;
        if dx * dx + dz * dz > 22 * 22 {
            continue;
        }
        if (pos.1 - bed.1).abs() > 8 {
            continue;
        }
        markers.push(*pos);
    }

    if let Some(pit) = best_forge_from_markers(arena, &markers, bed, inward) {
        return pit;
    }
    if let Some(pit) = best_forge_basin(arena, bed, spawn_b, inward) {
        return pit;
    }
    let fallback = nearest_to(
        &[spawn_b, (bed.0 + inward.0 * 4, bed.1, bed.2 + inward.1 * 4)],
        spawn_b,
    );
    standing_above(arena, fallback.0, spawn_b.1, fallback.2).unwrap_or(spawn)
}

fn best_forge_from_markers(
    arena: &Arena,
    markers: &[BlockPos3],
    bed: BlockPos3,
    inward: (i32, i32),
) -> Option<Vec3> {
    if markers.is_empty() {
        return None;
    }
    let cx = markers.iter().map(|p| p.0).sum::<i32>() / markers.len() as i32;
    let cy = markers.iter().map(|p| p.1).sum::<i32>() / markers.len() as i32;
    let cz = markers.iter().map(|p| p.2).sum::<i32>() / markers.len() as i32;
    let mut best = None;
    let mut best_score = i32::MIN;
    for dx in -4..=4 {
        for dz in -4..=4 {
            for dy in -3..=3 {
                let x = cx + dx;
                let y = cy + dy + 1;
                let z = cz + dz;
                if !is_standing_pad(arena, x, y, z) && !is_drop_column(arena, x, y, z) {
                    continue;
                }
                let bdx = x - bed.0;
                let bdz = z - bed.2;
                if bdx * bdx + bdz * bdz < 4 {
                    continue;
                }
                let along = bdx * inward.0 + bdz * inward.1;
                if along < 2 {
                    continue;
                }
                let near = markers
                    .iter()
                    .filter(|p| (p.0 - x).abs() <= 2 && (p.2 - z).abs() <= 2)
                    .count() as i32;
                let basin = basin_score(arena, x, y, z);
                let score = near * 20 + basin * 6 + along - (dx.abs() + dz.abs());
                if score > best_score {
                    best_score = score;
                    best = Some(standing_vec(x, y, z));
                }
            }
        }
    }
    best
}

fn best_forge_basin(
    arena: &Arena,
    bed: BlockPos3,
    spawn: BlockPos3,
    inward: (i32, i32),
) -> Option<Vec3> {
    let mut best = None;
    let mut best_score = i32::MIN;
    for r in 3i32..=16 {
        for dx in -r..=r {
            for dz in -r..=r {
                if dx.abs() != r && dz.abs() != r {
                    continue;
                }
                let along = dx * inward.0 + dz * inward.1;
                if along < 3 {
                    continue;
                }
                let x = bed.0 + dx;
                let z = bed.2 + dz;
                for y in (spawn.1 - 4)..=(spawn.1 + 2) {
                    if !is_drop_column(arena, x, y, z) && !is_standing_pad(arena, x, y, z) {
                        continue;
                    }
                    let basin = basin_score(arena, x, y, z);
                    if basin < 2 {
                        continue;
                    }
                    let score = basin * 10 + along - (dx.abs() + dz.abs());
                    if score > best_score {
                        best_score = score;
                        best = Some(standing_vec(x, y, z));
                    }
                }
            }
        }
    }
    best
}

fn snap_shop_pads(arena: &Arena, spawn: Vec3, forge: Vec3, bed: BlockPos3) -> (Vec3, Vec3) {
    let spawn_b = spawn.block();
    let forge_b = forge.block();
    let inward = inward_xz(bed);
    let perp = (-inward.1.signum(), inward.0.signum());
    let perp = if perp.0 == 0 && perp.1 == 0 {
        (1, 0)
    } else {
        perp
    };
    let pads = shop_pad_candidates(arena, spawn_b, forge_b, bed);
    let shop = best_flank(&pads, spawn_b, perp, 1)
        .or_else(|| first_flank(arena, spawn_b, perp, 1))
        .unwrap_or_else(|| standing_vec(spawn_b.0 + perp.0 * 4, spawn_b.1, spawn_b.2 + perp.1 * 4));
    let upgrades = best_flank(&pads, spawn_b, perp, -1)
        .or_else(|| first_flank(arena, spawn_b, perp, -1))
        .unwrap_or_else(|| standing_vec(spawn_b.0 - perp.0 * 4, spawn_b.1, spawn_b.2 - perp.1 * 4));
    (
        ensure_pad(arena, shop, spawn_b),
        ensure_pad(arena, upgrades, spawn_b),
    )
}

fn ensure_pad(arena: &Arena, pos: Vec3, spawn: BlockPos3) -> Vec3 {
    let b = pos.block();
    if is_standing_pad(arena, b.0, b.1, b.2) {
        return pos;
    }
    nearby_stand(arena, spawn.0, spawn.2, spawn.1)
        .map(|(x, fy, z)| standing_vec(x, fy + 1, z))
        .filter(|p| {
            let d = (p.x - f64::from(spawn.0)).hypot(p.z - f64::from(spawn.2));
            (2.0..=10.0).contains(&d)
        })
        .unwrap_or(pos)
}

fn shop_pad_candidates(
    arena: &Arena,
    spawn: BlockPos3,
    forge: BlockPos3,
    bed: BlockPos3,
) -> Vec<BlockPos3> {
    let mut pads = Vec::new();
    for dx in -8..=8 {
        for dz in -8..=8 {
            let d2 = dx * dx + dz * dz;
            if !(9..=64).contains(&d2) {
                continue;
            }
            for dy in -2..=2 {
                let pos = (spawn.0 + dx, spawn.1 + dy, spawn.2 + dz);
                if pos == forge || pos == bed {
                    continue;
                }
                if is_standing_pad(arena, pos.0, pos.1, pos.2)
                    && has_walk_room(arena, pos.0, pos.1, pos.2)
                {
                    pads.push(pos);
                }
            }
        }
    }
    pads
}

fn best_flank(pads: &[BlockPos3], spawn: BlockPos3, perp: (i32, i32), sign: i32) -> Option<Vec3> {
    let mut best = None;
    let mut best_score = i32::MIN;
    for &(x, y, z) in pads {
        let dx = x - spawn.0;
        let dz = z - spawn.2;
        let along = dx * perp.0 + dz * perp.1;
        if along * sign <= 0 {
            continue;
        }
        let dist = dx.abs() + dz.abs();
        if !(3..=10).contains(&dist) {
            continue;
        }
        let score = along.abs() * 4 - (dist - 4).abs();
        if score > best_score {
            best_score = score;
            best = Some(standing_vec(x, y, z));
        }
    }
    best
}

fn first_flank(arena: &Arena, spawn: BlockPos3, perp: (i32, i32), sign: i32) -> Option<Vec3> {
    let perp = (perp.0.signum(), perp.1.signum());
    for dist in 3..=6 {
        let x = spawn.0 + perp.0 * dist * sign;
        let z = spawn.2 + perp.1 * dist * sign;
        for dy in -2..=2 {
            let y = spawn.1 + dy;
            if is_standing_pad(arena, x, y, z) && has_walk_room(arena, x, y, z) {
                return Some(standing_vec(x, y, z));
            }
        }
        for ox in -1..=1 {
            for oz in -1..=1 {
                let x = x + ox;
                let z = z + oz;
                for dy in -2..=2 {
                    let y = spawn.1 + dy;
                    if is_standing_pad(arena, x, y, z) && has_walk_room(arena, x, y, z) {
                        return Some(standing_vec(x, y, z));
                    }
                }
            }
        }
    }
    None
}

fn has_walk_room(arena: &Arena, x: i32, y: i32, z: i32) -> bool {
    [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .iter()
        .filter(|(dx, dz)| arena.get((x + dx, y, z + dz)).is_air())
        .count()
        >= 2
}

fn is_drop_column(arena: &Arena, x: i32, y: i32, z: i32) -> bool {
    arena.get((x, y, z)).is_air() && arena.get((x, y + 1, z)).is_air() && arena.solid((x, y - 1, z))
}

fn basin_score(arena: &Arena, x: i32, y: i32, z: i32) -> i32 {
    let mut n = 0;
    for (dx, dz) in [
        (1, 0),
        (-1, 0),
        (0, 1),
        (0, -1),
        (1, 1),
        (1, -1),
        (-1, 1),
        (-1, -1),
    ] {
        if arena.solid((x + dx, y, z + dz)) {
            n += 1;
        }
        if is_forge_marker(arena.get((x + dx, y - 1, z + dz)))
            || is_forge_marker(arena.get((x + dx, y, z + dz)))
        {
            n += 2;
        }
    }
    n
}

fn is_forge_marker(block: BwBlock) -> bool {
    match block {
        BwBlock::IronBlock | BwBlock::GoldBlock => true,
        BwBlock::Map(id) => matches!(
            Block::from_state_id(BlockStateId::new_or_air(id)).name,
            "furnace"
                | "hopper"
                | "ender_chest"
                | "chest"
                | "trapped_chest"
                | "anvil"
                | "cauldron"
                | "water_cauldron"
                | "iron_block"
                | "gold_block"
        ),
        _ => false,
    }
}

fn inward_xz(bed: BlockPos3) -> (i32, i32) {
    let x = -bed.0.signum();
    let z = -bed.2.signum();
    if x == 0 && z == 0 { (0, -1) } else { (x, z) }
}

fn standing_above(arena: &Arena, x: i32, around_y: i32, z: i32) -> Option<Vec3> {
    for dy in -4..=4 {
        let y = around_y + dy;
        if is_standing_pad(arena, x, y, z) || is_drop_column(arena, x, y, z) {
            return Some(standing_vec(x, y, z));
        }
    }
    None
}

fn playable_y(map: &MapConfig) -> i32 {
    let mut ys: Vec<i32> = crate::team::TeamColor::ALL
        .iter()
        .map(|c| map.team(*c).bed.y.round() as i32)
        .collect();
    ys.sort_unstable();
    ys.get(ys.len() / 2).copied().unwrap_or(70)
}

fn snap_or_pad(arena: &mut Arena, at: Vec3, playable: i32, top: BwBlock) -> Vec3 {
    let x = at.x.round() as i32;
    let z = at.z.round() as i32;
    if let Some((sx, sy, sz)) = nearby_stand(arena, x, z, playable) {
        return Vec3::new(f64::from(sx) + 0.5, f64::from(sy + 1), f64::from(sz) + 0.5);
    }
    let y = playable.max(arena.void_y + 4).max(arena.min.1 + 1);
    for dx in -2..=2 {
        for dz in -2..=2 {
            arena.insert_original((x + dx, y, z + dz), BwBlock::Sandstone);
        }
    }
    arena.insert_original((x, y + 1, z), top);
    Vec3::new(f64::from(x) + 0.5, f64::from(y + 1), f64::from(z) + 0.5)
}

fn nearby_stand(arena: &Arena, x: i32, z: i32, playable: i32) -> Option<(i32, i32, i32)> {
    for r in 0i32..=4 {
        for dx in -r..=r {
            for dz in -r..=r {
                if dx.abs() != r && dz.abs() != r && r > 0 {
                    continue;
                }
                if let Some(fy) = arena.floor_y(x + dx, z + dz, playable, 16, 10)
                    && (fy - playable).abs() <= 16
                {
                    return Some((x + dx, fy, z + dz));
                }
            }
        }
    }
    None
}

fn map_team_mut(map: &mut MapConfig, color: TeamColor) -> &mut TeamSpot {
    match color {
        TeamColor::Red => &mut map.red,
        TeamColor::Blue => &mut map.blue,
        TeamColor::Green => &mut map.green,
        TeamColor::Yellow => &mut map.yellow,
    }
}

fn pos_vec(pos: &BlockPos3) -> Vec3 {
    Vec3::new(
        f64::from(pos.0) + 0.5,
        f64::from(pos.1),
        f64::from(pos.2) + 0.5,
    )
}

fn centroid(points: &[BlockPos3]) -> Option<BlockPos3> {
    if points.is_empty() {
        return None;
    }
    let n = points.len() as i64;
    let x = points.iter().map(|p| i64::from(p.0)).sum::<i64>() / n;
    let y = points.iter().map(|p| i64::from(p.1)).sum::<i64>() / n;
    let z = points.iter().map(|p| i64::from(p.2)).sum::<i64>() / n;
    Some((x as i32, y as i32, z as i32))
}

fn nearest_to(points: &[BlockPos3], origin: BlockPos3) -> BlockPos3 {
    points
        .iter()
        .copied()
        .min_by_key(|p| {
            let dx = p.0 - origin.0;
            let dz = p.2 - origin.2;
            dx * dx + dz * dz
        })
        .unwrap_or(origin)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arena::Arena;
    use crate::map::{BUNDLED, builtin_map, resolve_map};
    use rustc_hash::FxHashMap;

    fn map_block(name: &str) -> BwBlock {
        BwBlock::Map(
            Block::from_name(name)
                .unwrap_or_else(|| panic!("{name}"))
                .default_state
                .id
                .as_u16(),
        )
    }

    #[test]
    fn standing_pad_allows_tripwire_hook_at_head() {
        let hook = crate::legacy::to_bw_block(131, 0);
        assert!(
            matches!(hook, BwBlock::Map(_)),
            "legacy 131 must not become stone, got {hook:?}"
        );
        let mut blocks = FxHashMap::default();
        blocks.insert((6, 65, 70), BwBlock::Glass(TeamColor::Red));
        blocks.insert((6, 67, 70), hook);
        let arena = Arena::new(blocks, 40);
        assert!(
            is_standing_pad(&arena, 6, 66, 70),
            "Eastwood Red upgrades have a tripwire hook at head height"
        );
        let mut stone_head = FxHashMap::default();
        stone_head.insert((6, 65, 70), BwBlock::Sandstone);
        stone_head.insert((6, 67, 70), BwBlock::Sandstone);
        let blocked = Arena::new(stone_head, 40);
        assert!(
            !is_standing_pad(&blocked, 6, 66, 70),
            "a full cube at head is still not a standing pad"
        );
    }

    #[test]
    fn standing_pad_allows_carpet_at_feet() {
        let mut blocks = FxHashMap::default();
        blocks.insert((6, 65, 70), BwBlock::Sandstone);
        blocks.insert((6, 66, 70), map_block("red_carpet"));
        let arena = Arena::new(blocks, 40);
        assert!(
            is_standing_pad(&arena, 6, 66, 70),
            "annotated Eastwood upgrades sit on carpet, not carved air"
        );
        let mut wool = FxHashMap::default();
        wool.insert((6, 65, 70), BwBlock::Sandstone);
        wool.insert((6, 66, 70), BwBlock::Wool(TeamColor::Red));
        let blocked = Arena::new(wool, 40);
        assert!(
            !is_standing_pad(&blocked, 6, 66, 70),
            "full cubes at feet are still not a standing pad"
        );
    }

    #[test]
    fn finds_four_beds() {
        let (map, arena) = builtin_map("d");
        let found = discover(map, &arena);
        for color in TeamColor::ALL {
            let bed = found.team(color).bed.block();
            assert!(arena.get(bed).is_bed() || arena.get((bed.0, bed.1, bed.2 - 1)).is_bed());
        }
        assert!(found.void_y <= 40);
    }

    #[test]
    fn snap_shared_gens_stamps_a_pad_over_void() {
        let (mut map, mut arena) = builtin_map("d");
        map.diamonds = vec![Vec3::new(50.0, 10.0, 50.0)];
        snap_shared_gens(&mut map, &mut arena);
        let d = map.diamonds[0];
        assert!(
            d.y > 30.0,
            "pad should sit on the playable layer, got {d:?}"
        );
        let pos = d.block();
        assert!(
            arena.floor_y(pos.0, pos.2, pos.1, 4, 2).is_some(),
            "stamped pad must be walkable"
        );
    }

    #[test]
    fn builtin_shop_pads_stand_and_flank_spawn() {
        let (map, arena) = builtin_map("d");
        let found = discover(map, &arena);
        for color in TeamColor::ALL {
            let spot = found.team(color);
            let shop = spot.shop.block();
            let up = spot.upgrades.block();
            assert!(
                is_standing_pad(&arena, shop.0, shop.1, shop.2),
                "{color:?} shop {shop:?} not standing"
            );
            assert!(
                is_standing_pad(&arena, up.0, up.1, up.2),
                "{color:?} upgrades {up:?} not standing"
            );
            let ds = (spot.shop.x - spot.spawn.x).hypot(spot.shop.z - spot.spawn.z);
            let du = (spot.upgrades.x - spot.spawn.x).hypot(spot.upgrades.z - spot.spawn.z);
            assert!((2.0..=10.0).contains(&ds), "{color:?} shop dist {ds}");
            assert!((2.0..=10.0).contains(&du), "{color:?} upgrades dist {du}");
        }
    }

    #[test]
    fn eastwood_lobby_sits_on_glass_roof_not_in_tower() {
        let map = MapConfig::bundled("eastwood").expect("bundled eastwood");
        let mut blocks = FxHashMap::default();
        for y in 59..=100 {
            for dx in -2..=2 {
                for dz in -2..=2 {
                    blocks.insert((dx, y, dz), BwBlock::Sandstone);
                }
            }
        }
        let glass = BwBlock::Map(Block::WHITE_STAINED_GLASS.default_state.id.as_u16());
        for dx in -4..=4 {
            for dz in -4..=4 {
                blocks.insert((dx, 117, dz), glass);
            }
        }
        let arena = Arena::new(blocks, 0);
        let found = discover(map, &arena);
        assert!(
            found.lobby.y >= 118.0,
            "lobby must stand on the glass roof, got {:?}",
            found.lobby
        );
        assert!(
            found.lobby.y < 120.0,
            "lobby should be the glass platform, not sky, got {:?}",
            found.lobby
        );
        assert!(
            found.lobby.x.abs() < 1.0 && found.lobby.z.abs() < 1.0,
            "lobby should stay at origin, got {:?}",
            found.lobby
        );
        let feet = found.lobby.block();
        assert!(
            feet.1 > 100,
            "lobby feet must be above the mid tower (y=100), got {feet:?}"
        );
        assert!(
            crate::live_world::is_safe_standing(&arena, feet.0, feet.1, feet.2),
            "glass roof should be a standing pad at {feet:?}"
        );
    }

    #[test]
    fn anvil_bases_have_real_forge_and_shop_pads() {
        let dir = std::path::Path::new("/tmp/bedwars-maps");
        for name in BUNDLED {
            if !dir.join(name).join("region").is_dir() {
                continue;
            }
            let (map, arena) = resolve_map(name, dir);
            for color in TeamColor::ALL {
                let spot = map.team(color);
                let forge = spot.forge.block();
                assert!(
                    is_standing_pad(&arena, forge.0, forge.1, forge.2)
                        || is_drop_column(&arena, forge.0, forge.1, forge.2),
                    "{name} {color:?} forge {:?} has no floor+air (spawn {:?} bed {:?})",
                    forge,
                    spot.spawn,
                    spot.bed
                );
                let bed = spot.bed.block();
                let dx = forge.0 - bed.0;
                let dz = forge.2 - bed.2;
                assert!(
                    dx * dx + dz * dz >= 4,
                    "{name} {color:?} forge sits on the bed: forge={forge:?} bed={bed:?}"
                );
                let shop = spot.shop.block();
                let up = spot.upgrades.block();
                assert!(
                    is_standing_pad(&arena, shop.0, shop.1, shop.2),
                    "{name} {color:?} shop {shop:?} not standing"
                );
                assert!(
                    is_standing_pad(&arena, up.0, up.1, up.2),
                    "{name} {color:?} upgrades {up:?} not standing"
                );
                let shop_d = (spot.shop.x - spot.spawn.x).hypot(spot.shop.z - spot.spawn.z);
                let up_d = (spot.upgrades.x - spot.spawn.x).hypot(spot.upgrades.z - spot.spawn.z);
                assert!(
                    (2.0..=12.0).contains(&shop_d),
                    "{name} {color:?} shop too far/close {shop_d}"
                );
                assert!(
                    (2.0..=12.0).contains(&up_d),
                    "{name} {color:?} upgrades too far/close {up_d}"
                );
            }
        }
    }
}
