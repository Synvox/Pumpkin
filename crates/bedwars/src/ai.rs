//! Role-based Bedwars bots that use the same shop, blocks, and combat as humans.

use crate::arena::{Arena, BlockPos3};
use crate::catalog::{BwBlock, ShopItem};
use crate::game::{BwMatch, UpgradeKind};
use crate::generators::GenKind;
use crate::player::{BotRole, Combatant};
use crate::shop::BuyResult;
use crate::team::TeamColor;
use crate::traps::TrapKind;

const BED_REACH: f64 = 5.5;
const HUNT_RANGE: f64 = 512.0;
const SAFE_DROP: i32 = 4;
const PILLAR_UP: f64 = 1.5;
const RUSH_WOOL: u16 = 48;
const GATHER_WOOL: u16 = 40;
const RESTOCK_WOOL: u16 = 1;

pub fn tick_bots(m: &mut BwMatch) {
    let n = m.players.len();
    for i in 0..n {
        if !m.players[i].bot || !m.players[i].is_alive() {
            continue;
        }
        try_fight(m, i);
        match m.players[i].role {
            BotRole::Defender => tick_defender(m, i),
            BotRole::Rusher => tick_rusher(m, i),
            BotRole::Gatherer => tick_gatherer(m, i),
        }
        try_fight(m, i);
    }
}

fn tick_defender(m: &mut BwMatch, i: usize) {
    shop_basics(m, i);
    let team = m.players[i].team;
    let forge = m.map.team(team).forge;
    let bed = m.map.team(team).bed.block();
    let bed_alive = m.teams[team.id() as usize].bed_alive;
    if let Some(j) = nearest_threat(m, i, bed, 16.0) {
        chase(m, i, j);
        return;
    }
    if !bed_alive {
        hunt_survivor(m, i);
        return;
    }
    if m.players[i].inv.wool < 8 {
        move_towards(m, i, forge.xyz(), 0.22);
        return;
    }
    let layer = defense_target(&m.players[i], bed);
    if m.arena.get(layer).is_air() {
        move_towards(
            m,
            i,
            (
                f64::from(layer.0) + 0.5,
                f64::from(layer.1) + 1.0,
                f64::from(layer.2) + 0.5,
            ),
            0.2,
        );
        if let Some(item) = m.players[i].inv.consume_defense_block() {
            let block = match item {
                ShopItem::EndStone => BwBlock::EndStone,
                ShopItem::OakPlanks => BwBlock::OakPlanks,
                _ => BwBlock::Wool(team),
            };
            let _ = m.place_block(i, layer, block);
        }
        return;
    }
    move_towards(m, i, forge.xyz(), 0.15);
}

fn tick_rusher(m: &mut BwMatch, i: usize) {
    shop_rush(m, i);
    if let Some(target) = nearest_enemy_bed(m, i) {
        let dest = (
            f64::from(target.0) + 0.5,
            f64::from(target.1) + 1.0,
            f64::from(target.2) + 0.5,
        );
        let reach = m.players[i].distance_to_point(dest.0, dest.1, dest.2);
        if reach < BED_REACH {
            let _ = m.break_bed(i, target);
            if m.players[i].inv.tnt > 0 {
                let _ = m.place_tnt(i, target);
            }
        }
    }
    if let Some(j) = nearest_enemy(m, i, 8.0) {
        chase(m, i, j);
        return;
    }
    if should_restock(m, i, RUSH_WOOL) {
        go_forge(m, i);
        return;
    }
    if let Some(target) = nearest_enemy_bed(m, i) {
        let dest = (
            f64::from(target.0) + 0.5,
            f64::from(target.1) + 1.0,
            f64::from(target.2) + 0.5,
        );
        let speed = m.players[i].difficulty.bridge_speed();
        move_towards(m, i, dest, speed);
        return;
    }
    hunt_survivor(m, i);
}

fn tick_gatherer(m: &mut BwMatch, i: usize) {
    shop_basics(m, i);
    shop_emerald_gear(m, i);
    if let Some(target) = nearest_enemy_bed(m, i) {
        let dest = (
            f64::from(target.0) + 0.5,
            f64::from(target.1) + 1.0,
            f64::from(target.2) + 0.5,
        );
        if m.players[i].distance_to_point(dest.0, dest.1, dest.2) < BED_REACH {
            let _ = m.break_bed(i, target);
        }
    }
    if let Some(j) = nearest_enemy(m, i, 8.0) {
        chase(m, i, j);
        return;
    }
    let team = m.players[i].team;
    let base = m.map.team(team).upgrades;
    let diamonds = m.players[i].inv.diamond;
    let emeralds = m.players[i].inv.emerald;
    if diamonds >= 4 || emeralds >= 1 {
        move_towards(m, i, base.xyz(), 0.28);
        if m.players[i].distance_to_point(base.x, base.y, base.z) < 3.0 {
            spend_diamonds(m, i);
            shop_emerald_gear(m, i);
        }
        return;
    }
    if nearest_enemy_bed(m, i).is_none() {
        hunt_survivor(m, i);
        return;
    }
    if should_restock(m, i, GATHER_WOOL) {
        go_forge(m, i);
        return;
    }
    if let Some(spot) = nearest_shared_gen(m, i) {
        let speed = m.players[i].difficulty.bridge_speed();
        move_towards(m, i, spot, speed);
    } else {
        go_forge(m, i);
    }
}

fn shop_basics(m: &mut BwMatch, i: usize) {
    if m.players[i].inv.wool < 16 {
        let _ = m.buy(i, ShopItem::Wool);
    }
    if m.players[i].inv.end_stone < 8 && m.players[i].inv.iron >= 24 {
        let _ = m.buy(i, ShopItem::EndStone);
    }
    if m.players[i].inv.stone_sword == 0 && m.players[i].inv.iron >= 10 {
        let _ = m.buy(i, ShopItem::StoneSword);
    }
    if m.players[i].inv.armor < crate::catalog::ArmorTier::Chainmail {
        let _ = m.buy(i, ShopItem::ChainmailArmor);
    }
}

fn shop_rush(m: &mut BwMatch, i: usize) {
    shop_basics(m, i);
    if m.players[i].inv.wool < 96 {
        let _ = m.buy(i, ShopItem::Wool);
    }
    if m.players[i].inv.iron_sword == 0 && m.players[i].inv.gold >= 7 {
        let _ = m.buy(i, ShopItem::IronSword);
    }
    if m.players[i].inv.knockback_stick == 0 && m.players[i].inv.gold >= 5 {
        let _ = m.buy(i, ShopItem::KnockbackStick);
    }
    if m.players[i].inv.armor < crate::catalog::ArmorTier::Iron {
        let _ = m.buy(i, ShopItem::IronArmor);
    }
    if m.players[i].inv.fireball < 2 && m.players[i].inv.iron >= 40 {
        let _ = m.buy(i, ShopItem::Fireball);
    }
    if m.players[i].inv.tnt == 0 && m.players[i].inv.gold >= 8 {
        let _ = m.buy(i, ShopItem::Tnt);
    }
    if m.players[i].inv.pickaxe == crate::catalog::PickaxeTier::None {
        let _ = m.buy(i, ShopItem::Pickaxe);
    }
    shop_emerald_gear(m, i);
}

fn shop_emerald_gear(m: &mut BwMatch, i: usize) {
    if m.players[i].inv.diamond_sword == 0 && m.players[i].inv.emerald >= 4 {
        let _ = m.buy(i, ShopItem::DiamondSword);
    }
    if m.players[i].inv.armor < crate::catalog::ArmorTier::Diamond && m.players[i].inv.emerald >= 6
    {
        let _ = m.buy(i, ShopItem::DiamondArmor);
    }
}

fn should_restock(m: &BwMatch, i: usize, want: u16) -> bool {
    let wool = m.players[i].inv.wool;
    if wool >= want {
        return false;
    }
    let spawn = m.map.team(m.players[i].team).spawn;
    let home = m.players[i].distance_to_point(spawn.x, spawn.y, spawn.z);
    home <= 14.0 || wool < RESTOCK_WOOL
}

fn go_forge(m: &mut BwMatch, i: usize) {
    let forge = m.map.team(m.players[i].team).forge;
    let d = m.players[i].distance_to_point(forge.x, forge.y, forge.z);
    if d > 2.2 {
        move_towards(m, i, forge.xyz(), 0.24);
    }
}

fn spend_diamonds(m: &mut BwMatch, i: usize) {
    let tries = [
        UpgradeKind::Sharpness,
        UpgradeKind::Forge,
        UpgradeKind::Protection,
        UpgradeKind::Trap(TrapKind::ItsATrap),
        UpgradeKind::HealPool,
        UpgradeKind::ManiacMiner,
    ];
    for kind in tries {
        if m.buy_upgrade(i, kind) == crate::upgrades::UpgradeBuy::Bought {
            return;
        }
    }
}

fn try_fight(m: &mut BwMatch, i: usize) {
    let range = m.players[i].difficulty.melee_range();
    let chance = m.players[i].difficulty.hit_chance();
    let Some(j) = nearest_enemy(m, i, range) else {
        return;
    };
    if rand_hit(m.seed, m.players[i].id.0.as_u128(), m.tick, chance) {
        m.melee(i, j);
    }
}

fn hunt_survivor(m: &mut BwMatch, i: usize) {
    let Some(j) = preferred_prey(m, i, HUNT_RANGE) else {
        return;
    };
    chase(m, i, j);
}

fn rand_hit(match_seed: u64, player: u128, tick: u64, chance: f32) -> bool {
    let mixed = player
        .wrapping_add(u128::from(match_seed))
        .wrapping_add(u128::from(tick))
        .wrapping_mul(6364136223846793005);
    let bits = (mixed ^ (mixed >> 64)) as u64;
    let unit = bits as f64 / (u64::MAX as f64);
    unit < f64::from(chance)
}

fn grounded_enemy(m: &BwMatch, hunter_y: f64, p: &Combatant) -> bool {
    if p.vy < -1.2 {
        return false;
    }
    let x = p.x.round() as i32;
    let z = p.z.round() as i32;
    let from = p.y.round() as i32;
    if m.arena.floor_y(x, z, from, 6, 1).is_some() {
        return true;
    }
    (hunter_y - p.y).abs() < 10.0
}

fn nearest_enemy(m: &BwMatch, i: usize, range: f64) -> Option<usize> {
    let team = m.players[i].team;
    let hunter_y = m.players[i].y;
    let mut best = None;
    let mut best_d = range;
    for (j, p) in m.players.iter().enumerate() {
        if j == i || p.team == team || !p.is_alive() {
            continue;
        }
        if !grounded_enemy(m, hunter_y, p) {
            continue;
        }
        let d = m.players[i].distance_to(p);
        if d < best_d {
            best_d = d;
            best = Some(j);
        }
    }
    best
}

/// Prefer bedless teams, then closest.
fn preferred_prey(m: &BwMatch, i: usize, range: f64) -> Option<usize> {
    let team = m.players[i].team;
    let hunter_y = m.players[i].y;
    let mut best = None;
    let mut best_key = (1u8, range);
    for (j, p) in m.players.iter().enumerate() {
        if j == i || p.team == team || !p.is_alive() {
            continue;
        }
        if !grounded_enemy(m, hunter_y, p) {
            continue;
        }
        let d = m.players[i].distance_to(p);
        if d >= range {
            continue;
        }
        let bedded = u8::from(m.teams[p.team.id() as usize].bed_alive);
        let key = (bedded, d);
        if best.is_none() || key < best_key {
            best_key = key;
            best = Some(j);
        }
    }
    best
}

fn nearest_threat(m: &BwMatch, i: usize, bed: BlockPos3, range: f64) -> Option<usize> {
    if let Some(j) = nearest_enemy(m, i, range) {
        return Some(j);
    }
    let team = m.players[i].team;
    let bx = f64::from(bed.0);
    let by = f64::from(bed.1);
    let bz = f64::from(bed.2);
    let mut best = None;
    let mut best_d = range;
    for (j, p) in m.players.iter().enumerate() {
        if p.team == team || !p.is_alive() {
            continue;
        }
        let d = p.distance_to_point(bx, by, bz);
        if d < best_d {
            best_d = d;
            best = Some(j);
        }
    }
    best
}

fn nearest_enemy_bed(m: &BwMatch, i: usize) -> Option<(i32, i32, i32)> {
    let team = m.players[i].team;
    let mut best = None;
    let mut best_d = f64::MAX;
    for color in TeamColor::ALL {
        if color == team || !m.teams[color.id() as usize].bed_alive {
            continue;
        }
        let bed = m.map.team(color).bed.block();
        let d =
            m.players[i].distance_to_point(f64::from(bed.0), f64::from(bed.1), f64::from(bed.2));
        if d < best_d {
            best_d = d;
            best = Some(bed);
        }
    }
    best
}

fn nearest_shared_gen(m: &BwMatch, i: usize) -> Option<(f64, f64, f64)> {
    let mut best = None;
    let mut best_d = f64::MAX;
    for g in &m.generators {
        if !matches!(g.kind, GenKind::Diamond | GenKind::Emerald) {
            continue;
        }
        let dest = (g.x, g.y + 1.0, g.z);
        let d = m.players[i].distance_to_point(dest.0, dest.1, dest.2);
        if d < best_d {
            best_d = d;
            best = Some(dest);
        }
    }
    best
}

fn chase(m: &mut BwMatch, i: usize, j: usize) {
    let dest = m.players[j].pos();
    let speed = m.players[i].difficulty.bridge_speed();
    move_towards(m, i, dest, speed);
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Step {
    x: f64,
    y: f64,
    z: f64,
    place: Option<BlockPos3>,
}

fn body_clear(arena: &Arena, x: i32, feet_y: i32, z: i32) -> bool {
    let body = feet_y + 1;
    arena.get((x, body, z)).is_air() && arena.get((x, body + 1, z)).is_air()
}

/// Greedy 3D step: walk map/placed floors, step up 1, drop up to 4, strafe around walls,
/// pillar toward higher dest, or place a bridge over void.
#[must_use]
fn choose_step(
    arena: &Arena,
    from: (f64, f64, f64),
    dest: (f64, f64, f64),
    speed: f64,
) -> Option<Step> {
    let (x, y, z) = from;
    let min_y = f64::from(arena.void_y + 2);
    let dest = (dest.0, dest.1.max(min_y), dest.2);
    let dx = dest.0 - x;
    let dz = dest.2 - z;
    let dist_xz = dx.hypot(dz);
    let step = speed.max(0.18);
    let cur_y = y.round() as i32;
    let dest_stand = dest.1.round() as i32;
    let bx0 = x.round() as i32;
    let bz0 = z.round() as i32;

    // Do not skybridge at a random climb height. Drop back to dest Y first.
    if cur_y > dest_stand + 2 {
        if let Some(fy) = arena.floor_y(bx0, bz0, dest_stand, 8, 2) {
            let stand = f64::from(fy + 1);
            if stand <= dest.1 + 2.5 && stand + 0.2 < y {
                return Some(Step {
                    x,
                    y: stand,
                    z,
                    place: None,
                });
            }
        }
        let ny = (y - 1.0).max(dest.1).max(min_y);
        let (nx, nz) = if dist_xz > 0.01 {
            (x + dx / dist_xz * step, z + dz / dist_xz * step)
        } else {
            (x, z)
        };
        return Some(Step {
            x: nx,
            y: ny,
            z: nz,
            place: None,
        });
    }

    if dist_xz < 0.35 {
        if dest.1 > y + PILLAR_UP {
            let pillar = (bx0, cur_y, bz0);
            if arena.get(pillar).is_air() {
                return Some(Step {
                    x,
                    y: y + 1.0,
                    z,
                    place: Some(pillar),
                });
            }
            if arena.solid(pillar) && body_clear(arena, bx0, cur_y, bz0) {
                return Some(Step {
                    x,
                    y: y + 1.0,
                    z,
                    place: None,
                });
            }
        }
        if dest.1 + 0.6 < y
            && let Some(fy) = arena.floor_y(bx0, bz0, cur_y - 1, 32, 0)
        {
            let ny = f64::from(fy + 1);
            if ny + 0.2 < y {
                return Some(Step {
                    x,
                    y: ny,
                    z,
                    place: None,
                });
            }
        }
        return None;
    }

    if dest_stand > cur_y + 1 {
        let pillar = (bx0, cur_y, bz0);
        if arena.get(pillar).is_air() && body_clear(arena, bx0, cur_y, bz0) {
            return Some(Step {
                x,
                y: y + 1.0,
                z,
                place: Some(pillar),
            });
        }
        if arena.solid(pillar) && body_clear(arena, bx0, cur_y, bz0) {
            return Some(Step {
                x,
                y: y + 1.0,
                z,
                place: None,
            });
        }
    }

    let headings = [
        (dx, dz),
        (dx - dz * 0.85, dz + dx * 0.85),
        (dx + dz * 0.85, dz - dx * 0.85),
        (-dz, dx),
        (dz, -dx),
        (1.0, 0.0),
        (-1.0, 0.0),
        (0.0, 1.0),
        (0.0, -1.0),
    ];
    let mut best: Option<(f64, Step)> = None;
    for require_progress in [true, false] {
        for (hx, hz) in headings {
            let len = hx.hypot(hz);
            if len < 0.01 {
                continue;
            }
            let nx = x + hx / len * step;
            let nz = z + hz / len * step;
            let bx = nx.round() as i32;
            let bz = nz.round() as i32;
            let nd = (dest.0 - nx).hypot(dest.2 - nz);
            if require_progress && nd + 0.04 >= dist_xz {
                continue;
            }
            if let Some(walk) = walkable(arena, nx, nz, bx, bz, cur_y)
                && walk.y <= dest.1.max(y) + 2.5
                && best.is_none_or(|(d, _)| nd < d)
            {
                best = Some((nd, walk));
            }
            let feet = (bx, cur_y - 1, bz);
            if arena.get(feet).is_air()
                && body_clear(arena, bx, cur_y - 1, bz)
                && best.is_none_or(|(d, _)| nd < d)
            {
                best = Some((
                    nd,
                    Step {
                        x: nx,
                        y,
                        z: nz,
                        place: Some(feet),
                    },
                ));
            }
        }
        if best.is_some() {
            break;
        }
    }
    best.map(|(_, step)| step)
}

fn walkable(arena: &Arena, nx: f64, nz: f64, bx: i32, bz: i32, cur_y: i32) -> Option<Step> {
    let feet_y = cur_y - 1;
    if arena.solid((bx, feet_y, bz)) && body_clear(arena, bx, feet_y, bz) {
        return Some(Step {
            x: nx,
            y: f64::from(feet_y + 1),
            z: nz,
            place: None,
        });
    }
    if arena.solid((bx, feet_y + 1, bz)) && body_clear(arena, bx, feet_y + 1, bz) {
        return Some(Step {
            x: nx,
            y: f64::from(feet_y + 2),
            z: nz,
            place: None,
        });
    }
    for drop in 1..=SAFE_DROP {
        let fy = feet_y - drop;
        if arena.solid((bx, fy, bz)) && body_clear(arena, bx, fy, bz) {
            return Some(Step {
                x: nx,
                y: f64::from(fy + 1),
                z: nz,
                place: None,
            });
        }
    }
    None
}

fn move_towards(m: &mut BwMatch, i: usize, dest: (f64, f64, f64), speed: f64) {
    if m.players[i].riding_knockback() {
        return;
    }
    let from = m.players[i].pos();
    let Some(step) = choose_step(&m.arena, from, dest, speed) else {
        return;
    };
    if let Some(pos) = step.place {
        place_block_at(m, i, pos);
        if m.arena.get(pos).is_air() {
            return;
        }
    }
    let p = &mut m.players[i];
    p.x = step.x;
    p.y = step.y;
    p.z = step.z;
    p.vy = 0.0;
    let dx = dest.0 - p.x;
    let dz = dest.2 - p.z;
    if dx.hypot(dz) > 0.01 {
        p.yaw = dx.atan2(dz).to_degrees() as f32;
    }
}

fn place_block_at(m: &mut BwMatch, i: usize, pos: (i32, i32, i32)) {
    if !m.arena.get(pos).is_air() {
        return;
    }
    if !m.players[i].inv.consume_bridge_block() {
        return;
    }
    let team = m.players[i].team;
    let _ = m.place_block(i, pos, BwBlock::Wool(team));
}

fn defense_target(p: &Combatant, bed: (i32, i32, i32)) -> (i32, i32, i32) {
    let ox = ((p.id.0.as_u128() >> 8) % 5) as i32 - 2;
    let oz = ((p.id.0.as_u128() >> 16) % 5) as i32 - 2;
    (bed.0 + ox, bed.1, bed.2 + oz)
}

/// Kept so shop `BuyResult` is considered used in strategy helpers.
#[must_use]
pub fn bought(result: BuyResult) -> bool {
    result == BuyResult::Bought
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustc_hash::FxHashMap;

    fn platform(y: i32, x0: i32, x1: i32, z0: i32, z1: i32) -> Arena {
        let mut blocks = FxHashMap::default();
        for x in x0..=x1 {
            for z in z0..=z1 {
                blocks.insert((x, y, z), BwBlock::Sandstone);
            }
        }
        Arena::new(blocks, 0)
    }

    #[test]
    fn rand_hit_lands_near_the_configured_chance() {
        let mut hits = 0u32;
        for t in 0..1_000u64 {
            if rand_hit(1, 99, t, 0.72) {
                hits += 1;
            }
        }
        assert!(
            (500..900).contains(&hits),
            "hit chance 0.72 should land in-range, got {hits}/1000"
        );
    }

    #[test]
    fn walks_on_map_blocks_without_placing() {
        let arena = platform(40, 0, 8, 0, 8);
        let step = choose_step(&arena, (2.5, 41.0, 2.5), (6.5, 41.0, 2.5), 0.4).unwrap();
        assert!(step.place.is_none());
        assert!(step.x > 2.5);
        assert!((step.y - 41.0).abs() < 0.01);
    }

    #[test]
    fn steps_up_one_block_ledge() {
        let mut blocks = FxHashMap::default();
        for x in 0..4 {
            blocks.insert((x, 40, 0), BwBlock::Sandstone);
        }
        for x in 4..8 {
            blocks.insert((x, 41, 0), BwBlock::Sandstone);
        }
        let arena = Arena::new(blocks, 0);
        let step = choose_step(&arena, (3.0, 41.0, 0.0), (6.0, 42.0, 0.0), 0.5).unwrap();
        assert!(step.y >= 41.5, "expected step-up, got y={}", step.y);
        assert!(step.place.is_none());
    }

    #[test]
    fn drops_onto_lower_solid() {
        let mut blocks = FxHashMap::default();
        for x in 0..4 {
            blocks.insert((x, 44, 0), BwBlock::Sandstone);
        }
        for x in 4..8 {
            blocks.insert((x, 42, 0), BwBlock::Sandstone);
        }
        let arena = Arena::new(blocks, 0);
        let step = choose_step(&arena, (3.0, 45.0, 0.0), (6.0, 43.0, 0.0), 0.5).unwrap();
        assert!(step.y <= 44.0, "expected drop, got y={}", step.y);
        assert!(step.place.is_none());
    }

    #[test]
    fn bridges_void_instead_of_walking_off() {
        let mut blocks = FxHashMap::default();
        for x in 0..3 {
            blocks.insert((x, 40, 0), BwBlock::Sandstone);
        }
        for x in 10..13 {
            blocks.insert((x, 40, 0), BwBlock::Sandstone);
        }
        let arena = Arena::new(blocks, 0);
        let step = choose_step(&arena, (2.6, 41.0, 0.0), (11.0, 41.0, 0.0), 0.5).unwrap();
        assert!(step.place.is_some(), "should place wool over void");
        let pos = step.place.unwrap();
        assert_eq!(pos.1, 40);
    }

    #[test]
    fn builtin_path_reaches_another_island() {
        let (map, mut arena) = crate::map::builtin_map("nav");
        let mut pos = map.red.spawn.xyz();
        let dest = (map.blue.bed.x, map.blue.bed.y + 1.0, map.blue.bed.z);
        let start_d = (pos.0 - dest.0).hypot(pos.2 - dest.2);
        for _ in 0..2_500 {
            let Some(step) = choose_step(&arena, pos, dest, 0.28) else {
                break;
            };
            if let Some(block) = step.place {
                arena.set_player_block(block, BwBlock::Wool(TeamColor::Red));
                if arena.get(block).is_air() {
                    break;
                }
            }
            pos = (step.x, step.y, step.z);
        }
        let end_d = (pos.0 - dest.0).hypot(pos.2 - dest.2);
        assert!(
            end_d < 8.0,
            "stuck {end_d:.1} from blue bed (started {start_d:.1}) at {pos:?}"
        );
    }

    #[test]
    fn drops_from_a_high_skybridge_toward_dest() {
        let arena = platform(40, 0, 12, 0, 4);
        let step = choose_step(&arena, (2.5, 70.0, 2.5), (10.5, 41.0, 2.5), 0.4).unwrap();
        assert!(
            step.y < 69.2,
            "should descend toward island height, got y={}",
            step.y
        );
        assert!(step.place.is_none(), "must not place a high skybridge");
    }

    #[test]
    fn strafes_around_a_wall() {
        let mut blocks = FxHashMap::default();
        for x in 0..10 {
            for z in 0..6 {
                blocks.insert((x, 40, z), BwBlock::Sandstone);
            }
        }
        for y in 41..=43 {
            blocks.insert((4, y, 2), BwBlock::OakLog);
            blocks.insert((4, y, 3), BwBlock::OakLog);
        }
        let arena = Arena::new(blocks, 0);
        let step = choose_step(&arena, (2.5, 41.0, 2.5), (7.5, 41.0, 2.5), 0.5).unwrap();
        assert!(step.place.is_none());
        assert!(
            step.z < 2.2 || step.z > 2.8 || step.x < 3.5,
            "should not walk into the wall column, got {step:?}"
        );
    }

    #[test]
    fn anvil_red_can_path_to_blue_bed() {
        let dir = std::path::Path::new("/tmp/bedwars-maps");
        if !dir.join("dreamgrove/region").is_dir() {
            return;
        }
        let (map, mut arena) = crate::map::resolve_map("dreamgrove", dir);
        let mut pos = map.red.spawn.xyz();
        let dest = (map.blue.bed.x, map.blue.bed.y + 1.0, map.blue.bed.z);
        let start_d = (pos.0 - dest.0).hypot(pos.2 - dest.2);
        for _ in 0..8_000 {
            let Some(step) = choose_step(&arena, pos, dest, 0.28) else {
                break;
            };
            if let Some(block) = step.place {
                arena.set_player_block(block, BwBlock::Wool(TeamColor::Red));
                if arena.get(block).is_air() {
                    break;
                }
            }
            pos = (step.x, step.y, step.z);
        }
        let end_d = (pos.0 - dest.0).hypot(pos.2 - dest.2);
        assert!(
            end_d < 10.0,
            "anvil path stuck {end_d:.1} from blue (start {start_d:.1}) at {pos:?} dest {dest:?}"
        );
    }
}
