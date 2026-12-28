//! Role-based Bedwars bots that use the same shop, blocks, and combat as humans.

use crate::catalog::{BwBlock, ShopItem};
use crate::game::{BwMatch, UpgradeKind};
use crate::generators::GenKind;
use crate::player::{BotRole, Combatant};
use crate::shop::BuyResult;
use crate::team::TeamColor;
use crate::traps::TrapKind;

pub fn tick_bots(m: &mut BwMatch) {
    let n = m.players.len();
    for i in 0..n {
        if !m.players[i].bot || !m.players[i].is_alive() {
            continue;
        }
        if m.tick % u64::from(m.players[i].difficulty.reaction().max(1)) != 0 {
            continue;
        }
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
    if m.players[i].inv.wool < 8 {
        walk_towards(m, i, forge.xyz(), 0.22);
        return;
    }
    let layer = defense_target(&m.players[i], bed);
    if m.arena.get(layer).is_air() {
        walk_towards(
            m,
            i,
            (f64::from(layer.0), f64::from(layer.1), f64::from(layer.2)),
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
    if let Some(j) = nearest_enemy(m, i, 16.0) {
        chase(m, i, j);
    } else {
        walk_towards(m, i, forge.xyz(), 0.15);
    }
}

fn tick_rusher(m: &mut BwMatch, i: usize) {
    shop_rush(m, i);
    if !m.players[i].inv.has_blocks() {
        let forge = m.map.team(m.players[i].team).forge;
        walk_towards(m, i, forge.xyz(), 0.22);
        return;
    }
    if let Some(j) = nearest_enemy(m, i, 8.0) {
        chase(m, i, j);
        return;
    }
    let Some(target) = nearest_enemy_bed(m, i) else {
        return;
    };
    let dest = (
        f64::from(target.0),
        f64::from(target.1) + 1.0,
        f64::from(target.2),
    );
    bridge_towards(m, i, dest);
    let _ = m.break_bed(i, target);
    if m.players[i].inv.tnt > 0 {
        let _ = m.place_tnt(i, target);
    }
    if m.players[i].inv.fireball > 0 && m.tick.is_multiple_of(40) {
        let _ = m.launch_fireball(i);
    }
}

fn tick_gatherer(m: &mut BwMatch, i: usize) {
    shop_basics(m, i);
    let team = m.players[i].team;
    let base = m.map.team(team).upgrades;
    if m.players[i].inv.diamond >= 4 {
        walk_towards(m, i, base.xyz(), 0.28);
        if m.players[i].distance_to_point(base.x, base.y, base.z) < 3.0 {
            spend_diamonds(m, i);
        }
        return;
    }
    if !m.players[i].inv.has_blocks() {
        let forge = m.map.team(team).forge;
        walk_towards(m, i, forge.xyz(), 0.22);
        return;
    }
    if let Some(spot) = nearest_shared_gen(m, i) {
        bridge_towards(m, i, spot);
    } else {
        let forge = m.map.team(team).forge;
        walk_towards(m, i, forge.xyz(), 0.22);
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
}

fn shop_rush(m: &mut BwMatch, i: usize) {
    shop_basics(m, i);
    if m.players[i].inv.iron_sword == 0 && m.players[i].inv.gold >= 7 {
        let _ = m.buy(i, ShopItem::IronSword);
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
    if rand_hit(m.players[i].id.0.as_u128(), m.tick, chance) {
        m.melee(i, j);
    }
}

fn rand_hit(seed: u128, tick: u64, chance: f32) -> bool {
    let mixed = seed
        .wrapping_add(u128::from(tick))
        .wrapping_mul(6364136223846793005);
    let unit = ((mixed >> 33) as f32) / (u32::MAX as f32);
    unit < chance
}

fn nearest_enemy(m: &BwMatch, i: usize, range: f64) -> Option<usize> {
    let team = m.players[i].team;
    let mut best = None;
    let mut best_d = range;
    for (j, p) in m.players.iter().enumerate() {
        if j == i || p.team == team || !p.is_alive() {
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
        let d = m.players[i].distance_to_point(g.x, g.y, g.z);
        if d < best_d {
            best_d = d;
            best = Some((g.x, g.y, g.z));
        }
    }
    best
}

fn chase(m: &mut BwMatch, i: usize, j: usize) {
    let dest = m.players[j].pos();
    walk_towards(m, i, dest, 0.32);
}

fn walk_towards(m: &mut BwMatch, i: usize, dest: (f64, f64, f64), speed: f64) {
    let p = &mut m.players[i];
    let dx = dest.0 - p.x;
    let dz = dest.2 - p.z;
    let dist = dx.hypot(dz);
    if dist < 0.2 {
        return;
    }
    let step = speed.max(p.difficulty.bridge_speed() * 0.5);
    p.x += dx / dist * step;
    p.z += dz / dist * step;
    p.y = dest.1;
    p.yaw = dx.atan2(dz).to_degrees() as f32;
}

fn bridge_towards(m: &mut BwMatch, i: usize, dest: (f64, f64, f64)) {
    let speed = m.players[i].difficulty.bridge_speed();
    place_underfoot(m, i);
    walk_towards(m, i, dest, speed);
    place_underfoot(m, i);
}

fn place_underfoot(m: &mut BwMatch, i: usize) {
    let (x, y, z) = m.players[i].pos();
    let pos = (x.round() as i32, y.round() as i32 - 1, z.round() as i32);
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
