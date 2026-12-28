//! Auto-discover beds, forges, generators, shops, void Y, and lobby spawn.

use rustc_hash::FxHashMap;

use crate::arena::{Arena, BlockPos3};
use crate::catalog::BwBlock;
use crate::map::{MapConfig, TeamSpot, Vec3};
use crate::team::TeamColor;

/// Scan an arena and fill missing `map.toml` fields.
#[must_use]
pub fn discover(mut map: MapConfig, arena: &Arena) -> MapConfig {
    let mut beds: FxHashMap<TeamColor, BlockPos3> = FxHashMap::default();
    let mut wool_clusters: FxHashMap<TeamColor, Vec<BlockPos3>> = FxHashMap::default();
    let mut iron = Vec::new();
    let mut gold = Vec::new();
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
            BwBlock::IronBlock => iron.push(*pos),
            BwBlock::GoldBlock => gold.push(*pos),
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
            // Stand on the bed. Offset spawns often hang over the 1.8.9 void.
            spot.spawn = Vec3::new(
                f64::from(bed.0) + 0.5,
                f64::from(bed.1 + 1),
                f64::from(bed.2) + 0.5,
            );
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
        let spawn = map.team(color).spawn.block();
        if let Some(forge) =
            nearest_to_team(&iron, &map, color).or_else(|| nearest_to_team(&gold, &map, color))
        {
            let dx = forge.0 - spawn.0;
            let dz = forge.2 - spawn.2;
            if dx * dx + dz * dz <= 20 * 20 {
                map_team_mut(&mut map, color).forge = pos_vec(&forge);
            } else {
                map_team_mut(&mut map, color).forge = map.team(color).spawn;
            }
        } else {
            map_team_mut(&mut map, color).forge = map.team(color).spawn;
        }
        map_team_mut(&mut map, color).shop = Vec3::new(
            f64::from(spawn.0 + 3),
            f64::from(spawn.1),
            f64::from(spawn.2),
        );
        map_team_mut(&mut map, color).upgrades = Vec3::new(
            f64::from(spawn.0 - 3),
            f64::from(spawn.1),
            f64::from(spawn.2),
        );
    }
    map.lobby = Vec3::new(0.5, f64::from(min_y.saturating_add(40).max(80)), 0.5);
    map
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

fn nearest_to_team(points: &[BlockPos3], map: &MapConfig, color: TeamColor) -> Option<BlockPos3> {
    let spawn = map.team(color).spawn.block();
    points.iter().copied().min_by_key(|p| {
        let dx = p.0 - spawn.0;
        let dz = p.2 - spawn.2;
        dx * dx + dz * dz
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::builtin_map;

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
}
