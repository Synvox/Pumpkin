//! Role-based Bedwars bots that use the same shop, blocks, and combat as humans.

use std::cmp::Ordering;
use std::collections::BinaryHeap;

use rustc_hash::FxHashMap;

use crate::arena::{Arena, BlockPos3};
use crate::catalog::{ArmorTier, BwBlock, ShopItem};
use crate::config::BotDifficulty;
use crate::game::{BwMatch, UpgradeKind};
use crate::generators::{FORGE_SPLIT_RADIUS, GenKind};
use crate::map::Vec3;
use crate::player::{
    BotRole, Combatant, PlayerId, SHOP_BUY_CADENCE, SHOP_BUY_RANGE, SHOP_MAX_TICKS, SHOP_MIN_TICKS,
    SHOP_STAND_RANGE, UPGRADE_MAX_TICKS, UPGRADE_MIN_TICKS, UPGRADE_STAND_RANGE,
};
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
const PLACE_CADENCE: u32 = 5;
pub const GRAVITY: f64 = 0.08;
pub const DRAG_Y: f64 = 0.98;
pub const JUMP_VY: f64 = 0.42;
pub const PLAYER_WIDTH: f64 = 0.6;
pub const PLAYER_HEIGHT: f64 = 1.8;
const HALF_W: f64 = PLAYER_WIDTH / 2.0;
/// Carpet collision height (1/16). Never treat carpet as a full-cube ledge.
const CARPET_HEIGHT: f64 = 0.0625;
/// Vanilla step-up. A ceiling two blocks up is not a floor.
const MAX_STEP_UP: f64 = 1.01;
const LAND_BELOW: f64 = 0.51;
const LAND_ABOVE: f64 = 0.35;
const DEFEND_RANGE: f64 = 14.0;
const IDLE_LIMIT: u32 = 40;
const PATH_RADIUS: i32 = 20;
const PATH_NODES: usize = 96;
const WALK_COST: u32 = 10;
const STEP_UP_COST: u32 = 80;
const OWN_BED_MINE_DX: i32 = 5;
const OWN_BED_MINE_DY: i32 = 3;
const SHOP_LEAVE_TICKS: u32 = 160;

/// One claimed offensive bridge per destination, per team.
#[derive(Debug, Clone)]
pub struct BridgeClaim {
    pub builder: PlayerId,
    pub dest: (i32, i32),
    pub waypoints: Vec<(f64, f64, f64)>,
    pub tip: (f64, f64, f64),
}

#[derive(Debug, Clone, Default)]
pub struct TeamPlan {
    pub bridges: FxHashMap<(i32, i32), BridgeClaim>,
}

#[must_use]
pub fn dest_key(x: f64, z: f64) -> (i32, i32) {
    (x.floor() as i32, z.floor() as i32)
}

pub fn tick_bots(m: &mut BwMatch) {
    assign_dynamic_roles(m);
    let n = m.players.len();
    for i in 0..n {
        if !m.players[i].bot || !m.players[i].is_alive() {
            continue;
        }
        mark_forge_visit(m, i);
        let before = progress_snapshot(m, i);
        let shopping = m.players[i].shop_ticks > 0 || m.players[i].upgrade_ticks > 0;
        if !shopping {
            try_fight(m, i);
        }
        match m.players[i].role {
            BotRole::Builder => tick_builder(m, i),
            BotRole::Bridger => tick_bridger(m, i),
            BotRole::Attacker => tick_attacker(m, i),
            BotRole::Gatherer => tick_gatherer(m, i),
        }
        if m.players[i].shop_ticks == 0 && m.players[i].upgrade_ticks == 0 {
            try_fight(m, i);
        }
        note_progress(m, i, before);
        if m.players[i].idle_ticks > IDLE_LIMIT && !intentional_wait(m, i) {
            unstick(m, i);
        }
    }
}

fn assign_dynamic_roles(m: &mut BwMatch) {
    let n = m.players.len();
    for i in 0..n {
        if !m.players[i].bot || !m.players[i].is_alive() {
            continue;
        }
        let team = m.players[i].team;
        let bed = m.map.team(team).bed.block();
        let bed_alive = m.teams[team.id() as usize].bed_alive;
        let threat = bed_alive && nearest_threat(m, i, bed, DEFEND_RANGE).is_some();
        let closest = closest_teammate_to_bed(m, team, bed);
        if threat && closest == Some(i) {
            m.players[i].role = BotRole::Builder;
            continue;
        }
        let home = m.players[i].home_role;
        let defense_done = bed_defense_complete(&m.arena, bed);
        m.players[i].role = match home {
            BotRole::Builder if !bed_alive || defense_done => BotRole::Attacker,
            other => other,
        };
    }
}

fn closest_teammate_to_bed(m: &BwMatch, team: TeamColor, bed: BlockPos3) -> Option<usize> {
    let bx = f64::from(bed.0);
    let by = f64::from(bed.1);
    let bz = f64::from(bed.2);
    m.players
        .iter()
        .enumerate()
        .filter(|(_, p)| p.bot && p.team == team && p.is_alive())
        .min_by(|(_, a), (_, b)| {
            a.distance_to_point(bx, by, bz)
                .partial_cmp(&b.distance_to_point(bx, by, bz))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(i, _)| i)
}

fn tick_builder(m: &mut BwMatch, i: usize) {
    let team = m.players[i].team;
    let bed = m.map.team(team).bed.block();
    let spawn = m.map.team(team).spawn.block();
    let bed_alive = m.teams[team.id() as usize].bed_alive;
    if let Some(j) = nearest_threat(m, i, bed, DEFEND_RANGE) {
        chase(m, i, j);
        return;
    }
    if !bed_alive {
        hunt_survivor(m, i);
        return;
    }
    if visit_shop(m, i, ShopKit::Defense) {
        return;
    }
    if m.players[i].inv.wool < 8
        && m.players[i].inv.end_stone < 4
        && m.players[i].inv.oak_planks < 4
    {
        go_forge(m, i);
        return;
    }
    let spawn_cell = (spawn.0, spawn.1, spawn.2);
    let mut cells = bed_defense_cells(&m.arena, bed);
    cells.extend(bed_defense_layer2(&m.arena, bed));
    if let Some(layer) = cells
        .into_iter()
        .find(|pos| *pos != spawn_cell && m.arena.get(*pos).is_air() && !would_trap_anyone(m, *pos))
    {
        stand_and_place_defense(m, i, team, spawn, layer);
        return;
    }
    hunt_survivor(m, i);
}

fn stand_and_place_defense(
    m: &mut BwMatch,
    i: usize,
    team: TeamColor,
    spawn: BlockPos3,
    layer: BlockPos3,
) {
    let lx = f64::from(layer.0) + 0.5;
    let lz = f64::from(layer.2) + 0.5;
    let sx = f64::from(spawn.0) + 0.5;
    let sz = f64::from(spawn.2) + 0.5;
    let dx = sx - lx;
    let dz = sz - lz;
    let len = dx.hypot(dz).max(0.001);
    let stand = (
        lx + dx / len * 1.35,
        f64::from(layer.1),
        lz + dz / len * 1.35,
    );
    move_towards(m, i, stand, 0.22);
    m.players[i].look_at(lx, f64::from(layer.1) + 0.5, lz);
    if m.tick % u64::from(PLACE_CADENCE) == 0
        && m.players[i].distance_to_point(lx, f64::from(layer.1), lz) < 4.5
        && let Some(item) = m.players[i].inv.consume_defense_block()
    {
        let block = match item {
            ShopItem::EndStone => BwBlock::EndStone,
            ShopItem::OakPlanks => BwBlock::OakPlanks,
            _ => BwBlock::Wool(team),
        };
        if m.place_block(i, layer, block) {
            m.players[i].swinging = true;
        }
    }
}

fn tick_bridger(m: &mut BwMatch, i: usize) {
    if smash_nearby_bed(m, i) {
        return;
    }
    if let Some(j) = nearest_enemy(m, i, 8.0) {
        chase(m, i, j);
        return;
    }
    if visit_shop(m, i, ShopKit::Rush) {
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
        travel_to(m, i, dest, true);
        return;
    }
    hunt_survivor(m, i);
}

fn tick_attacker(m: &mut BwMatch, i: usize) {
    if smash_nearby_bed(m, i) {
        return;
    }
    if let Some(j) = nearest_enemy(m, i, 8.0) {
        chase(m, i, j);
        return;
    }
    if visit_shop(m, i, ShopKit::Rush) {
        return;
    }
    if should_restock(m, i, GATHER_WOOL) {
        go_forge(m, i);
        return;
    }
    if let Some(dest) = attacker_dest(m, i) {
        travel_to(m, i, dest, false);
        return;
    }
    hunt_survivor(m, i);
}

fn smash_nearby_bed(m: &mut BwMatch, i: usize) -> bool {
    let Some(target) = nearest_enemy_bed(m, i) else {
        return false;
    };
    let dest = (
        f64::from(target.0) + 0.5,
        f64::from(target.1) + 1.0,
        f64::from(target.2) + 0.5,
    );
    if m.players[i].distance_to_point(dest.0, dest.1, dest.2) >= BED_REACH {
        return false;
    }
    let _ = m.break_bed(i, target);
    if m.players[i].inv.tnt > 0 {
        let _ = m.place_tnt(i, target);
    }
    true
}

fn attacker_dest(m: &BwMatch, i: usize) -> Option<(f64, f64, f64)> {
    let team = m.players[i].team;
    let plan = &m.plans[team.id() as usize];
    let mut beds: Vec<_> = TeamColor::ALL
        .into_iter()
        .filter(|c| *c != team && m.teams[c.id() as usize].bed_alive)
        .map(|c| m.map.team(c).bed)
        .collect();
    beds.sort_by(|a, b| {
        m.players[i]
            .distance_to_point(a.x, a.y, a.z)
            .partial_cmp(&m.players[i].distance_to_point(b.x, b.y, b.z))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut follow = None;
    let mut unclaimed = None;
    for bed in beds {
        let dest = (bed.x, bed.y + 1.0, bed.z);
        let key = dest_key(dest.0, dest.2);
        if plan.bridges.contains_key(&key) {
            if follow.is_none() {
                follow = Some(dest);
            }
        } else if unclaimed.is_none() {
            unclaimed = Some(dest);
        }
    }
    follow.or(unclaimed)
}

fn tick_gatherer(m: &mut BwMatch, i: usize) {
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
    if visit_shop(m, i, ShopKit::Gather) {
        return;
    }
    if visit_upgrades(m, i) {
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
        travel_to(m, i, spot, false);
    } else {
        go_forge(m, i);
    }
}

fn travel_to(m: &mut BwMatch, i: usize, dest: (f64, f64, f64), may_claim: bool) {
    let key = dest_key(dest.0, dest.2);
    let team = m.players[i].team.id() as usize;
    let id = m.players[i].id;
    let speed = m.players[i].difficulty.walk_speed();
    let owner_alive = m.plans[team]
        .bridges
        .get(&key)
        .is_some_and(|c| player_alive(m, c.builder));
    let i_own = m.plans[team]
        .bridges
        .get(&key)
        .is_some_and(|c| c.builder == id);
    if owner_alive && !i_own {
        let builder_id = m.plans[team].bridges[&key].builder;
        let tip = m.plans[team].bridges[&key].tip;
        let follow = m
            .players
            .iter()
            .find(|p| p.id == builder_id)
            .map(Combatant::pos)
            .unwrap_or(tip);
        move_towards_ex(m, i, follow, speed, false);
        return;
    }
    if may_claim || i_own || !owner_alive && m.plans[team].bridges.contains_key(&key) {
        claim_bridge(m, i, key, dest);
        let bridged = move_towards_ex(m, i, dest, speed, true);
        if bridged && let Some(claim) = m.plans[team].bridges.get_mut(&key) {
            claim.tip = m.players[i].pos();
            claim.waypoints.push(claim.tip);
        }
        return;
    }
    move_towards_ex(m, i, dest, speed, false);
}

fn claim_bridge(m: &mut BwMatch, i: usize, key: (i32, i32), dest: (f64, f64, f64)) {
    let team = m.players[i].team.id() as usize;
    let id = m.players[i].id;
    let pos = m.players[i].pos();
    let adopt = m.plans[team]
        .bridges
        .get(&key)
        .is_none_or(|claim| claim.builder == id || !player_alive(m, claim.builder));
    if !adopt {
        return;
    }
    if let Some(claim) = m.plans[team].bridges.get_mut(&key) {
        claim.builder = id;
        return;
    }
    m.plans[team].bridges.insert(
        key,
        BridgeClaim {
            builder: id,
            dest: key,
            waypoints: vec![pos],
            tip: pos,
        },
    );
    let _ = dest;
}

fn player_alive(m: &BwMatch, id: PlayerId) -> bool {
    m.players.iter().any(|p| p.id == id && p.is_alive())
}

struct Progress {
    x: f64,
    y: f64,
    z: f64,
    placed: u32,
    buys: u32,
}

fn progress_snapshot(m: &BwMatch, i: usize) -> Progress {
    Progress {
        x: m.players[i].x,
        y: m.players[i].y,
        z: m.players[i].z,
        placed: m.players[i].blocks_placed,
        buys: m.players[i].shop_buys,
    }
}

fn note_progress(m: &mut BwMatch, i: usize, before: Progress) {
    let p = &m.players[i];
    let moved = (p.x - before.x).hypot(p.z - before.z).hypot(p.y - before.y) > 0.04;
    let working = p.blocks_placed > before.placed || p.shop_buys > before.buys || p.swinging;
    if moved || working || intentional_wait(m, i) {
        m.players[i].idle_ticks = 0;
    } else {
        m.players[i].idle_ticks = m.players[i].idle_ticks.saturating_add(1);
    }
}

fn mark_forge_visit(m: &mut BwMatch, i: usize) {
    let forge = m.map.team(m.players[i].team).forge;
    if m.players[i].distance_to_point(forge.x, forge.y, forge.z) <= FORGE_SPLIT_RADIUS {
        m.players[i].visited_forge = true;
    }
}

fn intentional_wait(m: &BwMatch, i: usize) -> bool {
    let p = &m.players[i];
    if p.shop_ticks > 0 || p.upgrade_ticks > 0 {
        return true;
    }
    let spot = m.map.team(p.team);
    p.distance_to_point(spot.forge.x, spot.forge.y, spot.forge.z) <= FORGE_SPLIT_RADIUS
        || p.distance_to_point(spot.shop.x, spot.shop.y, spot.shop.z) <= SHOP_STAND_RANGE
        || p.distance_to_point(spot.upgrades.x, spot.upgrades.y, spot.upgrades.z)
            <= UPGRADE_STAND_RANGE
}

fn unstick(m: &mut BwMatch, i: usize) {
    m.players[i].idle_ticks = 0;
    m.players[i].mining = None;
    if intentional_wait(m, i) {
        look_idle(m, i);
        return;
    }
    if m.players[i].inv.wool < 16 {
        go_forge(m, i);
        return;
    }
    match m.players[i].role {
        BotRole::Builder => {
            let bed = m.map.team(m.players[i].team).bed.block();
            if bed_defense_complete(&m.arena, bed) {
                m.players[i].role = BotRole::Attacker;
                if let Some(dest) = attacker_dest(m, i) {
                    travel_to(m, i, dest, false);
                }
            } else {
                go_forge(m, i);
            }
        }
        BotRole::Gatherer => {
            if let Some(spot) = nearest_shared_gen(m, i) {
                travel_to(m, i, spot, false);
            } else {
                go_forge(m, i);
            }
        }
        _ => {
            if let Some(dest) = attacker_dest(m, i) {
                travel_to(m, i, dest, m.players[i].role == BotRole::Bridger);
            } else {
                hunt_survivor(m, i);
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ShopKit {
    Defense,
    Rush,
    Gather,
}

fn npc_stand_point(npc: Vec3, spawn: Vec3) -> (f64, f64, f64) {
    let dx = spawn.x - npc.x;
    let dz = spawn.z - npc.z;
    let len = dx.hypot(dz);
    if len < 0.2 {
        return (npc.x + 1.6, npc.y, npc.z);
    }
    (npc.x + dx / len * 1.6, npc.y, npc.z + dz / len * 1.6)
}

fn can_afford(inv: &crate::inventory::BwInventory, item: ShopItem) -> bool {
    let price = item.price();
    inv.currency(price.currency) >= price.amount
}

fn wanted_shop_items(p: &Combatant, kit: ShopKit) -> Vec<ShopItem> {
    let mut items = Vec::new();
    let wool_cap = match kit {
        ShopKit::Defense | ShopKit::Gather => 16,
        ShopKit::Rush => 96,
    };
    if p.inv.wool < wool_cap {
        items.push(ShopItem::Wool);
    }
    if p.inv.end_stone < 8 {
        items.push(ShopItem::EndStone);
    }
    if matches!(kit, ShopKit::Rush | ShopKit::Gather) {
        if p.inv.stone_sword == 0 && p.inv.iron_sword == 0 && p.inv.diamond_sword == 0 {
            items.push(ShopItem::StoneSword);
        }
        if p.inv.armor < ArmorTier::Chainmail {
            items.push(ShopItem::ChainmailArmor);
        }
        if p.inv.iron_sword == 0 && p.inv.diamond_sword == 0 {
            items.push(ShopItem::IronSword);
        }
        if p.inv.knockback_stick == 0 {
            items.push(ShopItem::KnockbackStick);
        }
        if p.inv.armor < ArmorTier::Iron {
            items.push(ShopItem::IronArmor);
        }
        if p.inv.fireball < 2 {
            items.push(ShopItem::Fireball);
        }
        if p.inv.tnt == 0 {
            items.push(ShopItem::Tnt);
        }
        if p.inv.pickaxe == crate::catalog::PickaxeTier::None {
            items.push(ShopItem::Pickaxe);
        }
        if p.inv.diamond_sword == 0 {
            items.push(ShopItem::DiamondSword);
        }
        if p.inv.armor < ArmorTier::Diamond {
            items.push(ShopItem::DiamondArmor);
        }
    }
    items
}

fn next_affordable(p: &Combatant, kit: ShopKit) -> Option<ShopItem> {
    wanted_shop_items(p, kit)
        .into_iter()
        .find(|item| can_afford(&p.inv, *item))
}

fn shop_linger_goal(difficulty: BotDifficulty, planned: u32) -> u32 {
    let base = match difficulty {
        BotDifficulty::Easy => 70,
        BotDifficulty::Normal => 60,
        BotDifficulty::Hard => 50,
    };
    (base + planned.saturating_mul(8)).clamp(SHOP_MIN_TICKS, SHOP_MAX_TICKS)
}

fn upgrade_linger_goal(difficulty: BotDifficulty) -> u32 {
    match difficulty {
        BotDifficulty::Easy => 56,
        BotDifficulty::Normal => 48,
        BotDifficulty::Hard => 40,
    }
    .clamp(UPGRADE_MIN_TICKS, UPGRADE_MAX_TICKS)
}

/// Walk to the Item Shop, face the villager, linger, then buy. True while this visit owns the tick.
fn visit_shop(m: &mut BwMatch, i: usize, kit: ShopKit) -> bool {
    let team = m.players[i].team;
    let shop = m.map.team(team).shop;
    let spawn = m.map.team(team).spawn;
    let dist = m.players[i].distance_to_point(shop.x, shop.y, shop.z);
    let at_shop = dist <= SHOP_BUY_RANGE;
    let wanted = wanted_shop_items(&m.players[i], kit);
    let affordable = next_affordable(&m.players[i], kit);
    let lingering = m.players[i].shop_ticks > 0;

    if m.players[i].shop_cooldown > 0 {
        m.players[i].shop_cooldown = m.players[i].shop_cooldown.saturating_sub(1);
        m.players[i].shop_ticks = 0;
        return false;
    }

    if !at_shop {
        m.players[i].shop_ticks = 0;
        if lingering {
            // Keep walking back if the visit already started.
        } else if affordable.is_none() || wanted.is_empty() || !m.players[i].visited_forge {
            return false;
        }
        let stand = npc_stand_point(shop, spawn);
        move_towards(m, i, stand, m.players[i].difficulty.walk_speed());
        return true;
    }

    if !lingering && (wanted.is_empty() || affordable.is_none() || !m.players[i].visited_forge) {
        m.players[i].shop_ticks = 0;
        return false;
    }

    m.players[i].look_at(shop.x, shop.y + 1.62, shop.z);
    m.players[i].shop_ticks = m.players[i].shop_ticks.saturating_add(1);
    let ticks = m.players[i].shop_ticks;
    let planned = wanted
        .iter()
        .filter(|item| can_afford(&m.players[i].inv, **item))
        .count() as u32;
    let goal = shop_linger_goal(m.players[i].difficulty, planned.max(1));

    if ticks >= SHOP_MIN_TICKS
        && (ticks - SHOP_MIN_TICKS).is_multiple_of(SHOP_BUY_CADENCE)
        && let Some(item) = affordable
    {
        let _ = m.buy(i, item);
    }

    let still_buying = next_affordable(&m.players[i], kit).is_some() && ticks < SHOP_MAX_TICKS;
    if ticks < goal || still_buying {
        return true;
    }
    m.players[i].shop_ticks = 0;
    m.players[i].shop_cooldown = SHOP_LEAVE_TICKS;
    false
}

/// Walk to Team Upgrades, face the villager, linger, then spend diamonds.
fn visit_upgrades(m: &mut BwMatch, i: usize) -> bool {
    let team = m.players[i].team;
    let npc = m.map.team(team).upgrades;
    let spawn = m.map.team(team).spawn;
    let dist = m.players[i].distance_to_point(npc.x, npc.y, npc.z);
    let at = dist <= UPGRADE_STAND_RANGE;
    let diamonds = m.players[i].inv.diamond;
    let lingering = m.players[i].upgrade_ticks > 0;
    if diamonds < 4 && !lingering {
        m.players[i].upgrade_ticks = 0;
        return false;
    }
    if !at {
        m.players[i].upgrade_ticks = 0;
        let stand = npc_stand_point(npc, spawn);
        move_towards(m, i, stand, m.players[i].difficulty.walk_speed());
        return true;
    }
    m.players[i].look_at(npc.x, npc.y + 1.62, npc.z);
    m.players[i].upgrade_ticks = m.players[i].upgrade_ticks.saturating_add(1);
    let ticks = m.players[i].upgrade_ticks;
    let goal = upgrade_linger_goal(m.players[i].difficulty);
    if ticks >= UPGRADE_MIN_TICKS && m.players[i].inv.diamond >= 4 {
        spend_diamonds(m, i);
    }
    if ticks < goal || (m.players[i].inv.diamond >= 4 && ticks < UPGRADE_MAX_TICKS) {
        return true;
    }
    m.players[i].upgrade_ticks = 0;
    false
}

fn should_restock(m: &BwMatch, i: usize, want: u16) -> bool {
    let wool = m.players[i].inv.wool;
    if wool >= want {
        return false;
    }
    if wool < RESTOCK_WOOL {
        return true;
    }
    let spawn = m.map.team(m.players[i].team).spawn;
    let home = m.players[i].distance_to_point(spawn.x, spawn.y, spawn.z);
    // Leave the pit once we have a working stack instead of camping for a full rush buy.
    home <= 14.0 && wool < 16
}

fn go_forge(m: &mut BwMatch, i: usize) {
    let forge = m.map.team(m.players[i].team).forge;
    let d = m.players[i].distance_to_point(forge.x, forge.y, forge.z);
    if d > 2.2 {
        move_towards(m, i, forge.xyz(), m.players[i].difficulty.walk_speed());
    } else {
        look_idle(m, i);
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
    let (tx, ty, tz) = (m.players[j].x, m.players[j].y + 1.5, m.players[j].z);
    m.players[i].look_at(tx, ty, tz);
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
    let speed = m.players[i].difficulty.walk_speed();
    let strafe = if m.tick % 14 == 0 { 0.35 } else { 0.0 };
    let dx = dest.0 - m.players[i].x;
    let dz = dest.2 - m.players[i].z;
    let len = dx.hypot(dz).max(0.001);
    let dest = (
        dest.0 + (-dz / len) * strafe,
        dest.1,
        dest.2 + (dx / len) * strafe,
    );
    let (tx, ty, tz) = (m.players[j].x, m.players[j].y + 1.5, m.players[j].z);
    m.players[i].look_at(tx, ty, tz);
    move_towards(m, i, dest, speed);
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Step {
    x: f64,
    y: f64,
    z: f64,
    place: Option<BlockPos3>,
    jump: bool,
    mine: Option<BlockPos3>,
    bridge: bool,
}

fn is_stair(block: BwBlock) -> bool {
    map_block_name(block).is_some_and(|name| name.contains("stair"))
}

fn walkable_body(block: BwBlock) -> bool {
    !occupies_headroom(block) || is_stair(block)
}

fn body_clear(arena: &Arena, x: i32, feet_y: i32, z: i32) -> bool {
    let body = feet_y + 1;
    walkable_body(arena.get((x, body, z))) && walkable_body(arena.get((x, body + 1, z)))
}

/// True if the 0.6×1.8 player AABB at `(x,y,z)` overlaps any solid block.
#[must_use]
pub fn aabb_overlaps_solid(arena: &Arena, x: f64, y: f64, z: f64) -> bool {
    aabb_blocked(arena, x, y, z)
}

/// Overlap in the torso/head, not the feet cell. A 1-block at foot height is a jump, not a phase.
#[must_use]
pub fn aabb_torso_overlaps_solid(arena: &Arena, x: f64, y: f64, z: f64) -> bool {
    aabb_blocked_from(arena, x, y + 1.0, z, PLAYER_HEIGHT - 1.0)
}

fn aabb_blocked_from(arena: &Arena, x: f64, y: f64, z: f64, height: f64) -> bool {
    let min_x = (x - HALF_W).floor() as i32;
    let max_x = (x + HALF_W - 1e-6).floor() as i32;
    let min_y = y.floor() as i32;
    let max_y = (y + height - 1e-6).floor() as i32;
    let min_z = (z - HALF_W).floor() as i32;
    let max_z = (z + HALF_W - 1e-6).floor() as i32;
    for bx in min_x..=max_x {
        for by in min_y..=max_y {
            for bz in min_z..=max_z {
                if collision_solid(arena.get((bx, by, bz))) {
                    return true;
                }
            }
        }
    }
    false
}

#[must_use]
pub fn aabb_blocked(arena: &Arena, x: f64, y: f64, z: f64) -> bool {
    aabb_blocked_from(arena, x, y, z, PLAYER_HEIGHT)
}

fn map_block_name(block: BwBlock) -> Option<&'static str> {
    if let BwBlock::Map(id) = block {
        Some(pumpkin_data::Block::from_state_id(pumpkin_data::BlockStateId::new_or_air(id)).name)
    } else {
        None
    }
}

fn is_carpet(block: BwBlock) -> bool {
    map_block_name(block).is_some_and(|name| name.contains("carpet"))
}

fn is_thin_prop(name: &str) -> bool {
    name.contains("carpet")
        || name.contains("torch")
        || name.contains("flower")
        || name.contains("button")
        || name.contains("pressure")
        || name.contains("sign")
        || name.contains("banner")
        || name.contains("chain")
        || name.contains("rail")
        || name.contains("tripwire")
        || name.contains("redstone_wire")
}

/// True if this cell blocks a 1.8-tall jump (slabs, stairs, full cubes). Carpet does not.
fn occupies_headroom(block: BwBlock) -> bool {
    if block.is_air() {
        return false;
    }
    if let Some(name) = map_block_name(block) {
        // Hooks are not a floor, but they fill the cell. Treating them as thin
        // lets bots snap onto Eastwood's oak window ledge under a y+2 hook.
        if name.contains("tripwire") {
            return true;
        }
        return !is_thin_prop(name);
    }
    true
}

fn collision_solid(block: BwBlock) -> bool {
    if block.is_air() {
        return false;
    }
    if let Some(name) = map_block_name(block) {
        let skip = name.contains("stair")
            || name.contains("slab")
            || name.contains("carpet")
            || name.contains("trapdoor")
            || name.contains("fence")
            || name.contains("wall")
            || name.contains("pane")
            || name.contains("ladder")
            || name.contains("sign")
            || name.contains("button")
            || name.contains("pressure")
            || name.contains("torch")
            || name.contains("flower")
            || name.contains("door")
            || name.contains("gate")
            || name.contains("banner")
            || name.contains("chain")
            || name.contains("bars");
        return !skip;
    }
    true
}

/// Standable surface top. Carpet is 1/16; ceilings two blocks up are ignored by callers.
fn support_top(block: BwBlock, by: i32) -> Option<f64> {
    if block.is_air() {
        return None;
    }
    if is_carpet(block) {
        return Some(f64::from(by) + CARPET_HEIGHT);
    }
    if let Some(name) = map_block_name(block) {
        if is_thin_prop(name) {
            return None;
        }
        // Stairs are walk-through for the AABB; stand on the block below.
        if name.contains("stair") {
            return None;
        }
    }
    Some(f64::from(by + 1))
}

fn aabb_occupies_from(arena: &Arena, x: f64, y: f64, z: f64, height: f64) -> bool {
    let min_x = (x - HALF_W).floor() as i32;
    let max_x = (x + HALF_W - 1e-6).floor() as i32;
    let min_y = y.floor() as i32;
    let max_y = (y + height - 1e-6).floor() as i32;
    let min_z = (z - HALF_W).floor() as i32;
    let max_z = (z + HALF_W - 1e-6).floor() as i32;
    for bx in min_x..=max_x {
        for by in min_y..=max_y {
            for bz in min_z..=max_z {
                if occupies_headroom(arena.get((bx, by, bz))) {
                    return true;
                }
            }
        }
    }
    false
}

fn head_blocked(arena: &Arena, x: f64, y: f64, z: f64) -> bool {
    aabb_occupies_from(arena, x, y + 1.0, z, PLAYER_HEIGHT - 1.0)
}

/// Headroom for a 1-block jump from `(x,y,z)`. Ignores walk-through stairs at the feet.
fn jump_clear(arena: &Arena, x: f64, y: f64, z: f64) -> bool {
    !head_blocked(arena, x, y + 1.0, z) && !aabb_blocked(arena, x, y + 1.0, z)
}

/// Highest standable top under the 0.6-wide feet AABB, ignoring ceilings above a 1-block step.
#[must_use]
pub fn aabb_ground_y(arena: &Arena, x: f64, y: f64, z: f64) -> Option<f64> {
    let min_x = (x - HALF_W).floor() as i32;
    let max_x = (x + HALF_W - 1e-6).floor() as i32;
    let min_z = (z - HALF_W).floor() as i32;
    let max_z = (z + HALF_W - 1e-6).floor() as i32;
    let feet = (y - 0.001).floor() as i32;
    let max_top = y + MAX_STEP_UP;
    let mut top: Option<f64> = None;
    for bx in min_x..=max_x {
        for bz in min_z..=max_z {
            for by in (feet.saturating_sub(2)..=feet.saturating_add(1)).rev() {
                if let Some(t) = support_top(arena.get((bx, by, bz)), by)
                    && t <= max_top
                {
                    top = Some(top.map_or(t, |u| u.max(t)));
                    break;
                }
            }
        }
    }
    top
}

/// One physics tick of vertical motion. `vy` is a single jump impulse while grounded;
/// a ceiling zeros upward speed without teleporting onto the roof.
#[must_use]
pub fn apply_vertical(arena: &Arena, x: f64, mut y: f64, z: f64, mut vy: f64) -> (f64, f64, bool) {
    let next_y = y + vy;
    if vy > 0.0 && head_blocked(arena, x, next_y, z) {
        vy = 0.0;
    } else {
        y = next_y;
    }
    vy = ((vy - GRAVITY) * DRAG_Y).clamp(-3.92, 8.0);
    settle_on_ground(arena, x, y, z, vy)
}

fn settle_on_ground(arena: &Arena, x: f64, y: f64, z: f64, vy: f64) -> (f64, f64, bool) {
    if vy <= 0.0
        && let Some(top) = aabb_ground_y(arena, x, y, z)
        && y <= top + LAND_ABOVE
        && y + LAND_BELOW >= top
    {
        return (top, 0.0, true);
    }
    if vy <= 0.0
        && aabb_overlaps_solid(arena, x, y, z)
        && let Some(top) = aabb_ground_y(arena, x, y + 1.0, z)
        && top > y
        && top <= y + MAX_STEP_UP
        && !head_blocked(arena, x, top, z)
        && !aabb_blocked(arena, x, top, z)
    {
        return (top, 0.0, true);
    }
    (y, vy, false)
}

/// Layer-1 Hypixel bed shell: the 8 blocks covering both halves' exposed faces + tops.
#[must_use]
pub fn bed_defense_cells(arena: &Arena, bed: BlockPos3) -> Vec<BlockPos3> {
    let halves = bed_halves(arena, bed);
    let mut cells = Vec::new();
    for &(x, y, z) in &halves {
        for pos in [
            (x, y + 1, z),
            (x + 1, y, z),
            (x - 1, y, z),
            (x, y, z + 1),
            (x, y, z - 1),
        ] {
            if halves.contains(&pos) {
                continue;
            }
            if arena.get(pos).is_bed() {
                continue;
            }
            if !cells.contains(&pos) {
                cells.push(pos);
            }
        }
    }
    cells
}

/// Outer reinforcement around the layer-1 shell.
#[must_use]
pub fn bed_defense_layer2(arena: &Arena, bed: BlockPos3) -> Vec<BlockPos3> {
    let layer1 = bed_defense_cells(arena, bed);
    let halves = bed_halves(arena, bed);
    let mut extra = Vec::new();
    for &(x, y, z) in &layer1 {
        for pos in [
            (x + 1, y, z),
            (x - 1, y, z),
            (x, y, z + 1),
            (x, y, z - 1),
            (x, y + 1, z),
        ] {
            if layer1.contains(&pos) || halves.contains(&pos) || arena.get(pos).is_bed() {
                continue;
            }
            if !extra.contains(&pos) {
                extra.push(pos);
            }
        }
    }
    extra
}

#[must_use]
pub fn bed_defense_complete(arena: &Arena, bed: BlockPos3) -> bool {
    let layer1 = bed_defense_cells(arena, bed);
    if layer1.iter().any(|pos| arena.get(*pos).is_air()) {
        return false;
    }
    let layer2 = bed_defense_layer2(arena, bed);
    let filled = layer2
        .iter()
        .filter(|pos| !arena.get(**pos).is_air())
        .count();
    filled >= layer2.len().min(8)
}

fn bed_halves(arena: &Arena, bed: BlockPos3) -> Vec<BlockPos3> {
    let mut halves = vec![bed];
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let n = (bed.0 + dx, bed.1, bed.2 + dz);
        if arena.get(n).is_bed() {
            halves.push(n);
            break;
        }
    }
    if halves.len() == 1 {
        halves.push((bed.0, bed.1, bed.2 + 1));
    }
    halves
}

fn torso_overlaps_block(p: &Combatant, pos: BlockPos3) -> bool {
    let bx0 = f64::from(pos.0);
    let by0 = f64::from(pos.1);
    let bz0 = f64::from(pos.2);
    let overlap_x = p.x + HALF_W > bx0 && p.x - HALF_W < bx0 + 1.0;
    let overlap_z = p.z + HALF_W > bz0 && p.z - HALF_W < bz0 + 1.0;
    let feet = p.y;
    let head = p.y + PLAYER_HEIGHT;
    overlap_x && overlap_z && head > by0 && feet < by0 + 1.0
}

fn would_trap_anyone(m: &BwMatch, pos: BlockPos3) -> bool {
    m.players
        .iter()
        .any(|p| p.is_alive() && torso_overlaps_block(p, pos))
}

fn xz_step(x: f64, y: f64, z: f64) -> Step {
    Step {
        x,
        y,
        z,
        place: None,
        jump: false,
        mine: None,
        bridge: false,
    }
}

fn stand_cell(x: f64, y: f64, z: f64) -> BlockPos3 {
    (x.floor() as i32, y.round() as i32, z.floor() as i32)
}

fn cell_center(cell: BlockPos3) -> (f64, f64, f64) {
    (
        f64::from(cell.0) + 0.5,
        f64::from(cell.1),
        f64::from(cell.2) + 0.5,
    )
}

fn cell_manhattan(a: BlockPos3, b: BlockPos3) -> i32 {
    (a.0 - b.0).abs() + (a.1 - b.1).abs() + (a.2 - b.2).abs()
}

fn clip_goal(start: BlockPos3, dest: BlockPos3, radius: i32) -> BlockPos3 {
    let dist = cell_manhattan(start, dest);
    if dist <= radius {
        return dest;
    }
    let scale = f64::from(radius) / f64::from(dist.max(1));
    (
        start.0 + ((f64::from(dest.0 - start.0)) * scale).round() as i32,
        start.1 + ((f64::from(dest.1 - start.1)) * scale).round() as i32,
        start.2 + ((f64::from(dest.2 - start.2)) * scale).round() as i32,
    )
}

fn can_stand(arena: &Arena, x: i32, y: i32, z: i32) -> bool {
    support_top(arena.get((x, y - 1, z)), y - 1).is_some() && body_clear(arena, x, y - 1, z)
}

fn near_own_bed(arena: &Arena, pos: BlockPos3, bed: BlockPos3) -> bool {
    bed_halves(arena, bed).into_iter().any(|half| {
        (pos.0 - half.0).abs() <= OWN_BED_MINE_DX
            && (pos.1 - half.1).abs() <= OWN_BED_MINE_DY
            && (pos.2 - half.2).abs() <= OWN_BED_MINE_DX
    })
}

/// Friendly bots never mine own-team wool or any player-placed block around their bed.
fn may_mine_player_block(
    arena: &Arena,
    pos: BlockPos3,
    miner: Option<(TeamColor, BlockPos3)>,
) -> bool {
    if !arena.solid(pos) || !arena.player_placed.contains(&pos) {
        return false;
    }
    let Some((team, bed)) = miner else {
        return true;
    };
    if near_own_bed(arena, pos, bed) {
        return false;
    }
    if let BwBlock::Wool(placed) = arena.get(pos)
        && placed == team
    {
        return false;
    }
    true
}

#[derive(Copy, Clone, Eq, PartialEq)]
struct PathNode {
    f: u32,
    g: u32,
    pos: BlockPos3,
}

impl Ord for PathNode {
    fn cmp(&self, other: &Self) -> Ordering {
        other
            .f
            .cmp(&self.f)
            .then_with(|| other.g.cmp(&self.g))
            .then_with(|| self.pos.cmp(&other.pos))
    }
}

impl PartialOrd for PathNode {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn path_heur(from: BlockPos3, dest: BlockPos3) -> u32 {
    let xz = (from.0 - dest.0).unsigned_abs() + (from.2 - dest.2).unsigned_abs();
    let dy = (from.1 - dest.1).unsigned_abs();
    xz * WALK_COST + dy * STEP_UP_COST
}

fn path_neighbors(arena: &Arena, pos: BlockPos3) -> Vec<(BlockPos3, u32)> {
    let mut out = Vec::with_capacity(4);
    let (x, y, z) = pos;
    for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
        let nx = x + dx;
        let nz = z + dz;
        if can_stand(arena, nx, y, nz) {
            out.push(((nx, y, nz), WALK_COST));
            continue;
        }
        if can_stand(arena, nx, y + 1, nz) {
            out.push(((nx, y + 1, nz), STEP_UP_COST));
            continue;
        }
        for drop in 1..=SAFE_DROP {
            if can_stand(arena, nx, y - drop, nz) {
                out.push(((nx, y - drop, nz), WALK_COST + (drop as u32) * 2));
                break;
            }
        }
    }
    out
}

fn reconstruct_path(
    parent: &FxHashMap<BlockPos3, BlockPos3>,
    start: BlockPos3,
    goal: BlockPos3,
) -> Vec<BlockPos3> {
    let mut cells = vec![goal];
    let mut cur = goal;
    let mut guard = 0;
    while cur != start {
        let Some(&prev) = parent.get(&cur) else {
            break;
        };
        cur = prev;
        cells.push(cur);
        guard += 1;
        if guard > PATH_NODES {
            break;
        }
    }
    cells.reverse();
    cells
}

/// Bounded 3D A* over standing cells. Same collision/headroom/step-up rules as walking.
fn find_path(arena: &Arena, start: BlockPos3, dest: BlockPos3) -> Vec<BlockPos3> {
    if start == dest {
        return vec![dest];
    }
    let goal = clip_goal(start, dest, PATH_RADIUS);
    if start == goal {
        return vec![goal];
    }
    let mut open = BinaryHeap::new();
    let mut g_score = FxHashMap::default();
    let mut parent = FxHashMap::default();
    g_score.insert(start, 0u32);
    open.push(PathNode {
        f: path_heur(start, goal),
        g: 0,
        pos: start,
    });
    let mut expanded = 0usize;
    while let Some(PathNode { g: sg, pos, .. }) = open.pop() {
        if pos == goal {
            return reconstruct_path(&parent, start, goal);
        }
        if g_score.get(&pos).copied() != Some(sg) {
            continue;
        }
        expanded += 1;
        if expanded > PATH_NODES {
            break;
        }
        for (next, cost) in path_neighbors(arena, pos) {
            if cell_manhattan(start, next) > PATH_RADIUS + 4 {
                continue;
            }
            let ng = sg.saturating_add(cost);
            if ng < g_score.get(&next).copied().unwrap_or(u32::MAX) {
                g_score.insert(next, ng);
                parent.insert(next, pos);
                open.push(PathNode {
                    f: ng.saturating_add(path_heur(next, goal)),
                    g: ng,
                    pos: next,
                });
            }
        }
    }
    let mut best: Option<(u32, BlockPos3)> = None;
    for &pos in g_score.keys() {
        if pos == start {
            continue;
        }
        let h = path_heur(pos, goal);
        if best.is_none_or(|(bh, _)| h < bh) {
            best = Some((h, pos));
        }
    }
    if let Some((_, pos)) = best {
        return reconstruct_path(&parent, start, pos);
    }
    Vec::new()
}

fn next_steer(
    arena: &Arena,
    from: (f64, f64, f64),
    dest: (f64, f64, f64),
    goal_slot: &mut Option<BlockPos3>,
    cells: &mut Vec<BlockPos3>,
    idx: &mut usize,
    placed_at: &mut usize,
    force: bool,
) -> (f64, f64, f64) {
    let dx = dest.0 - from.0;
    let dz = dest.2 - from.2;
    if dx.hypot(dz) < 3.5 {
        return dest;
    }
    let cur = stand_cell(from.0, from.1, from.2);
    let goal = stand_cell(dest.0, dest.1, dest.2);
    let placed = arena.player_placed.len();
    let stale = force || cells.is_empty();
    if stale {
        *cells = find_path(arena, cur, goal);
        let clipped = clip_goal(cur, goal, PATH_RADIUS);
        if cells
            .last()
            .is_none_or(|last| cell_manhattan(*last, clipped) > 2)
        {
            cells.clear();
            cells.push(cur);
        }
        *goal_slot = Some(goal);
        *idx = 0;
        *placed_at = placed;
    }
    while *idx < cells.len() && cells[*idx] == cur {
        *idx += 1;
    }
    if *idx < cells.len() {
        cell_center(cells[*idx])
    } else {
        dest
    }
}

fn steer_player(m: &mut BwMatch, i: usize, dest: (f64, f64, f64)) -> (f64, f64, f64) {
    let from = m.players[i].pos();
    let dist = (dest.0 - from.0).hypot(dest.2 - from.2);
    let stalled = m.players[i].idle_ticks > 10;
    let due = m.tick % 20 == (i as u64) % 20;
    let has_path = !m.players[i].path_cells.is_empty();
    if dist < 6.0 && !stalled {
        return dest;
    }
    let repath = stalled || due;
    if !repath && !has_path {
        return dest;
    }
    let player = &mut m.players[i];
    next_steer(
        &m.arena,
        from,
        dest,
        &mut player.path_goal,
        &mut player.path_cells,
        &mut player.path_i,
        &mut player.path_placed,
        repath,
    )
}

/// Greedy 3D step: walk floors, jump 1-block ledges, mine enemy player-placed walls,
/// strafe around 2+ map walls, or place a bridge over void. Never writes Y;
/// gravity in `BwMatch::tick_players` owns vertical motion.
#[must_use]
#[cfg_attr(not(test), allow(dead_code))]
fn choose_step(
    arena: &Arena,
    from: (f64, f64, f64),
    dest: (f64, f64, f64),
    speed: f64,
    bridge_speed: f64,
    on_ground: bool,
) -> Option<Step> {
    choose_step_for(arena, from, dest, speed, bridge_speed, on_ground, None)
}

#[must_use]
fn choose_step_for(
    arena: &Arena,
    from: (f64, f64, f64),
    dest: (f64, f64, f64),
    speed: f64,
    bridge_speed: f64,
    on_ground: bool,
    miner: Option<(TeamColor, BlockPos3)>,
) -> Option<Step> {
    let (x, y, z) = from;
    let min_y = f64::from(arena.void_y + 2);
    let dest = (dest.0, dest.1.max(min_y), dest.2);
    let dx = dest.0 - x;
    let dz = dest.2 - z;
    let dist_xz = dx.hypot(dz);
    let step = speed.clamp(0.18, 0.28);
    let bstep = bridge_speed.clamp(0.04, 0.14);
    let cur_y = y.round() as i32;
    let dest_stand = dest.1.round() as i32;
    let bx0 = x.round() as i32;
    let bz0 = z.round() as i32;

    if !on_ground {
        if dist_xz < 0.01 {
            return None;
        }
        let nx = x + dx / dist_xz * step;
        let nz = z + dz / dist_xz * step;
        if aabb_blocked(arena, nx, y, nz) {
            return None;
        }
        return Some(xz_step(nx, y, nz));
    }

    if dist_xz < 0.35 {
        if dest.1 > y + PILLAR_UP {
            let pillar = (bx0, cur_y, bz0);
            if arena.get(pillar).is_air() && jump_clear(arena, x, y, z) {
                return Some(Step {
                    x,
                    y,
                    z,
                    place: Some(pillar),
                    jump: true,
                    mine: None,
                    bridge: false,
                });
            }
            if arena.solid(pillar)
                && body_clear(arena, bx0, cur_y, bz0)
                && jump_clear(arena, x, y, z)
            {
                return Some(Step {
                    x,
                    y,
                    z,
                    place: None,
                    jump: true,
                    mine: None,
                    bridge: false,
                });
            }
        }
        return None;
    }

    if dest_stand > cur_y + 1 {
        let pillar = (bx0, cur_y, bz0);
        if arena.get(pillar).is_air()
            && body_clear(arena, bx0, cur_y, bz0)
            && jump_clear(arena, x, y, z)
        {
            return Some(Step {
                x,
                y,
                z,
                place: Some(pillar),
                jump: true,
                mine: None,
                bridge: false,
            });
        }
        if arena.solid(pillar) && body_clear(arena, bx0, cur_y, bz0) && jump_clear(arena, x, y, z) {
            return Some(Step {
                x,
                y,
                z,
                place: None,
                jump: true,
                mine: None,
                bridge: false,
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
            if let Some(mine) = player_placed_in_body(arena, bx, cur_y, bz, miner) {
                return Some(Step {
                    x,
                    y,
                    z,
                    place: None,
                    jump: false,
                    mine: Some(mine),
                    bridge: false,
                });
            }
            if let Some(walk) = walkable(arena, nx, y, nz, bx, bz, cur_y) {
                let land = aabb_ground_y(arena, walk.x, y, walk.z)
                    .or_else(|| aabb_ground_y(arena, walk.x, y + 1.0, walk.z));
                let rises = walk.jump || land.is_some_and(|top| top > y + 0.45);
                // Stair doorways occupy the body cell but stay at floor Y.
                // Skip only a real step-up when dest is not above us.
                if rises && (dest_stand <= cur_y || !require_progress) {
                    continue;
                }
                if best.is_none_or(|(d, _)| nd < d) {
                    best = Some((nd, walk));
                }
            }
            let ahead = (
                x.round() as i32 + hx.signum() as i32,
                cur_y - 1,
                z.round() as i32 + hz.signum() as i32,
            );
            let feet_opts = [(bx, cur_y - 1, bz), ahead];
            for feet in feet_opts {
                if dest_stand + 2 >= cur_y
                    && arena.get(feet).is_air()
                    && body_clear(arena, feet.0, cur_y - 1, feet.2)
                    && !aabb_blocked(arena, nx, y, nz)
                    && best.is_none_or(|(d, _)| nd < d)
                {
                    let bx_move = x + hx / len * bstep;
                    let bz_move = z + hz / len * bstep;
                    best = Some((
                        nd,
                        Step {
                            x: bx_move,
                            y,
                            z: bz_move,
                            place: Some(feet),
                            jump: false,
                            mine: None,
                            bridge: true,
                        },
                    ));
                    break;
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    if let Some((_, step)) = best {
        return Some(step);
    }
    if dist_xz < 0.01 {
        return None;
    }
    // Walk off only when dest is below us (gravity drop), never at the same
    // height into uncovered void — that is a bridge, handled above.
    if dest_stand + 2 >= cur_y {
        return None;
    }
    let nx = x + dx / dist_xz * step;
    let nz = z + dz / dist_xz * step;
    if aabb_blocked(arena, nx, y, nz) {
        None
    } else {
        Some(xz_step(nx, y, nz))
    }
}

fn player_placed_in_body(
    arena: &Arena,
    bx: i32,
    cur_y: i32,
    bz: i32,
    miner: Option<(TeamColor, BlockPos3)>,
) -> Option<BlockPos3> {
    for by in [cur_y, cur_y + 1] {
        let pos = (bx, by, bz);
        if may_mine_player_block(arena, pos, miner) {
            return Some(pos);
        }
    }
    None
}

fn walkable(arena: &Arena, nx: f64, y: f64, nz: f64, bx: i32, bz: i32, cur_y: i32) -> Option<Step> {
    let feet_y = cur_y - 1;
    if support_top(arena.get((bx, feet_y, bz)), feet_y).is_some()
        && body_clear(arena, bx, feet_y, bz)
    {
        if !aabb_blocked(arena, nx, y, nz) && aabb_ground_y(arena, nx, y, nz).is_some() {
            return Some(xz_step(nx, y, nz));
        }
        if jump_clear(arena, nx, y, nz)
            && !aabb_blocked(arena, nx, y + 1.0, nz)
            && aabb_ground_y(arena, nx, y + 1.0, nz).is_some()
        {
            return Some(Step {
                x: nx,
                y,
                z: nz,
                place: None,
                jump: true,
                mine: None,
                bridge: false,
            });
        }
        return None;
    }
    if occupies_headroom(arena.get((bx, feet_y + 1, bz)))
        && body_clear(arena, bx, feet_y + 1, bz)
        && jump_clear(arena, nx, y, nz)
    {
        return Some(Step {
            x: nx,
            y,
            z: nz,
            place: None,
            jump: true,
            mine: None,
            bridge: false,
        });
    }
    for drop in 1..=SAFE_DROP {
        let fy = feet_y - drop;
        if support_top(arena.get((bx, fy, bz)), fy).is_some() && body_clear(arena, bx, fy, bz) {
            if aabb_blocked(arena, nx, y, nz) {
                return None;
            }
            return Some(xz_step(nx, y, nz));
        }
    }
    None
}

fn move_towards(m: &mut BwMatch, i: usize, dest: (f64, f64, f64), speed: f64) {
    move_towards_ex(m, i, dest, speed, true);
}

fn move_towards_ex(
    m: &mut BwMatch,
    i: usize,
    dest: (f64, f64, f64),
    speed: f64,
    allow_bridge: bool,
) -> bool {
    if m.players[i].riding_knockback() {
        look_idle(m, i);
        return false;
    }
    if continue_mining(m, i) {
        return false;
    }
    let over_void = !m.players[i].on_ground
        && m.players[i].vy < 0.0
        && aabb_ground_y(&m.arena, m.players[i].x, m.players[i].y, m.players[i].z).is_none();
    if over_void {
        m.players[i].pitch = m.players[i].pitch.clamp(-25.0, 35.0);
        return false;
    }
    let from = m.players[i].pos();
    let on_ground = m.players[i].on_ground;
    let team = m.players[i].team;
    let own_bed = m.map.team(team).bed.block();
    let steer = if on_ground {
        steer_player(m, i, dest)
    } else {
        dest
    };
    let Some(step) = choose_step_for(
        &m.arena,
        from,
        steer,
        speed,
        m.players[i].difficulty.bridge_speed(),
        on_ground,
        Some((team, own_bed)),
    ) else {
        look_idle(m, i);
        m.players[i].sneaking = false;
        return false;
    };
    if step.bridge && !allow_bridge {
        look_idle(m, i);
        m.players[i].sneaking = false;
        return false;
    }
    if let Some(pos) = step.mine {
        start_mining(m, i, pos);
        return false;
    }
    let travel_dx = step.x - from.0;
    let travel_dz = step.z - from.2;
    let mut bridged = false;
    if step.bridge {
        m.players[i].sneaking = true;
        m.players[i].face_bridge_back(travel_dx, travel_dz);
        if rand_hit(
            m.seed,
            m.players[i].id.0.as_u128(),
            m.tick,
            m.players[i].difficulty.bridge_slip(),
        ) {
            m.players[i].sneaking = false;
            m.players[i].x = step.x;
            m.players[i].z = step.z;
            m.players[i].on_ground = false;
            return false;
        }
        if let Some(pos) = step.place {
            place_block_at(m, i, pos);
            m.players[i].face_bridge_back(travel_dx, travel_dz);
            m.players[i].sneaking = true;
            if !m.arena.get(pos).is_air() {
                bridged = true;
            }
            if m.arena.get(pos).is_air() {
                return bridged;
            }
        }
    } else {
        m.players[i].sneaking = false;
        if let Some(pos) = step.place {
            place_block_at(m, i, pos);
            if m.arena.get(pos).is_air() {
                return false;
            }
        }
        m.players[i].face_walk(travel_dx, travel_dz);
    }
    if step.jump && m.players[i].on_ground && jump_clear(&m.arena, from.0, from.1, from.2) {
        m.players[i].vy = JUMP_VY;
        m.players[i].on_ground = false;
    }
    let y = m.players[i].y;
    if !aabb_blocked(&m.arena, step.x, y, step.z)
        && (step.jump
            || !m.players[i].on_ground
            || aabb_ground_y(&m.arena, step.x, y, step.z).is_some()
            || step.bridge)
    {
        m.players[i].x = step.x;
        m.players[i].z = step.z;
    }
    if !step.bridge {
        let dx = m.players[i].x - from.0;
        let dz = m.players[i].z - from.2;
        m.players[i].face_walk(dx, dz);
    }
    bridged
}

fn look_idle(m: &mut BwMatch, i: usize) {
    let team = m.players[i].team;
    let mut dest = m.map.team(team).spawn.xyz();
    dest.1 += 1.5;
    let mut best = f64::MAX;
    for (j, other) in m.players.iter().enumerate() {
        if j == i || !other.is_alive() {
            continue;
        }
        let d = m.players[i].distance_to(other);
        if d < best && d < 16.0 {
            best = d;
            dest = (other.x, other.y + 1.5, other.z);
        }
    }
    if best > 15.0 {
        let shop = m.map.team(team).shop;
        dest = (shop.x, shop.y + 1.5, shop.z);
    }
    let dx = dest.0 - m.players[i].x;
    let dz = dest.2 - m.players[i].z;
    if dx.hypot(dz) < 0.2 {
        m.players[i].clamp_idle_pitch();
        return;
    }
    m.players[i].look_at(dest.0, dest.1, dest.2);
    m.players[i].clamp_idle_pitch();
}

fn continue_mining(m: &mut BwMatch, i: usize) -> bool {
    let Some((pos, left)) = m.players[i].mining else {
        return false;
    };
    let team = m.players[i].team;
    let own_bed = m.map.team(team).bed.block();
    if !may_mine_player_block(&m.arena, pos, Some((team, own_bed))) && !m.arena.get(pos).is_bed() {
        m.players[i].mining = None;
        return false;
    }
    m.players[i].look_at(
        f64::from(pos.0) + 0.5,
        f64::from(pos.1) + 0.5,
        f64::from(pos.2) + 0.5,
    );
    m.players[i].swinging = true;
    if left <= 1 {
        m.players[i].mining = None;
        let _ = m.arena.try_break(pos, Some(team), false);
    } else {
        m.players[i].mining = Some((pos, left - 1));
    }
    true
}

fn start_mining(m: &mut BwMatch, i: usize, pos: BlockPos3) {
    let ticks = mine_ticks(m.arena.get(pos));
    m.players[i].mining = Some((pos, ticks));
    m.players[i].look_at(
        f64::from(pos.0) + 0.5,
        f64::from(pos.1) + 0.5,
        f64::from(pos.2) + 0.5,
    );
    m.players[i].swinging = true;
}

fn mine_ticks(block: BwBlock) -> u32 {
    match block {
        BwBlock::Wool(_) | BwBlock::Glass(_) => 8,
        BwBlock::OakPlanks => 12,
        BwBlock::EndStone => 24,
        _ => 16,
    }
}

fn place_block_at(m: &mut BwMatch, i: usize, pos: (i32, i32, i32)) {
    if !m.arena.get(pos).is_air() {
        return;
    }
    if would_trap_anyone(m, pos) {
        return;
    }
    if !m.players[i].inv.consume_bridge_block() {
        return;
    }
    let team = m.players[i].team;
    m.players[i].sneaking = true;
    m.players[i].look_at(
        f64::from(pos.0) + 0.5,
        f64::from(pos.1),
        f64::from(pos.2) + 0.5,
    );
    if m.place_block(i, pos, BwBlock::Wool(team)) {
        m.players[i].swinging = true;
    }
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

    fn follow(
        arena: &mut Arena,
        mut pos: (f64, f64, f64),
        dest: (f64, f64, f64),
        ticks: u32,
    ) -> (f64, f64, f64) {
        let mut vy = 0.0;
        let mut on_ground;
        let mut goal_slot = None;
        let mut cells = Vec::new();
        let mut idx = 0usize;
        let mut placed_at = 0usize;
        for _ in 0..ticks {
            let settled = apply_vertical(arena, pos.0, pos.1, pos.2, vy);
            pos.1 = settled.0;
            vy = settled.1;
            on_ground = settled.2;
            if !on_ground && vy < 0.0 && aabb_ground_y(arena, pos.0, pos.1, pos.2).is_none() {
                continue;
            }
            let steer = if on_ground {
                next_steer(
                    arena,
                    pos,
                    dest,
                    &mut goal_slot,
                    &mut cells,
                    &mut idx,
                    &mut placed_at,
                    false,
                )
            } else {
                dest
            };
            let Some(step) = choose_step(arena, pos, steer, 0.28, 0.085, on_ground) else {
                continue;
            };
            if let Some(block) = step.place {
                arena.set_player_block(block, BwBlock::Wool(TeamColor::Red));
                continue;
            }
            if step.jump && on_ground && jump_clear(arena, pos.0, pos.1, pos.2) {
                vy = JUMP_VY;
            }
            if !aabb_blocked(arena, step.x, pos.1, step.z)
                && (step.jump
                    || !on_ground
                    || aabb_ground_y(arena, step.x, pos.1, step.z).is_some())
            {
                pos.0 = step.x;
                pos.2 = step.z;
            }
        }
        pos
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
        let step =
            choose_step(&arena, (2.5, 41.0, 2.5), (6.5, 41.0, 2.5), 0.4, 0.085, true).unwrap();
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
        let mut arena = Arena::new(blocks, 0);
        let pos = follow(&mut arena, (3.0, 41.0, 0.0), (6.0, 42.0, 0.0), 40);
        assert!(
            pos.1 >= 41.8,
            "expected to land on the 1-block ledge, got y={}",
            pos.1
        );
        assert!(
            pos.0 > 3.8,
            "should move onto the higher blocks, x={}",
            pos.0
        );
    }

    fn red_carpet() -> BwBlock {
        BwBlock::Map(
            pumpkin_data::Block::from_name("red_carpet")
                .expect("red_carpet")
                .default_state
                .id
                .as_u16(),
        )
    }

    /// Eastwood-like shop alcove: floor 65, carpet at 66, roof at 68, open toward -Z.
    fn shop_alcove() -> Arena {
        let mut blocks = FxHashMap::default();
        let carpet = red_carpet();
        for x in -8..=8 {
            for z in 54..=72 {
                blocks.insert((x, 65, z), BwBlock::Sandstone);
            }
            for z in 68..=72 {
                blocks.insert((x, 66, z), carpet);
                blocks.insert((x, 68, z), BwBlock::Sandstone);
            }
            for y in 66..=67 {
                blocks.insert((x, y, 72), BwBlock::Sandstone);
            }
        }
        for z in 68..=72 {
            for y in 66..=67 {
                blocks.insert((-8, y, z), BwBlock::Sandstone);
                blocks.insert((8, y, z), BwBlock::Sandstone);
            }
        }
        Arena::new(blocks, 0)
    }

    #[test]
    fn carpet_under_alcove_roof_does_not_snap_onto_roof() {
        let arena = shop_alcove();
        let shop = (-5.5, 66.0, 70.5);
        let (y, vy, on_ground) = apply_vertical(&arena, shop.0, shop.1, shop.2, 0.0);
        assert!(on_ground, "must stay grounded in the shop");
        assert!(
            y < 66.2,
            "carpet is 1/16, not a full cube; y={y} would be the roof path"
        );
        assert!(vy.abs() < 1e-6);

        let mut y = 66.0;
        let mut vy = JUMP_VY;
        let mut max_y = y;
        for _ in 0..20 {
            let step = apply_vertical(&arena, shop.0, y, shop.2, vy);
            y = step.0;
            vy = step.1;
            max_y = max_y.max(y);
        }
        assert!(
            max_y < 67.0,
            "jump/ceiling must not mount the roof, max_y={max_y}"
        );
        assert!(y < 66.2, "must land back on the alcove floor, y={y}");
    }

    #[test]
    fn walks_out_of_roofed_shop_without_jumping() {
        let mut arena = shop_alcove();
        let shop = (-5.5, 66.0, 70.5);
        let bed = (0.5, 66.0, 55.5);
        let step = choose_step(&arena, shop, bed, 0.25, 0.085, true).expect("path out of shop");
        assert!(
            !step.jump,
            "carpet is not a 1-block ledge, got jump step {step:?}"
        );
        assert!(
            (step.y - 66.0).abs() < 0.01,
            "Y is gravity-owned, got y={}",
            step.y
        );
        let pos = follow(&mut arena, shop, bed, 200);
        assert!(
            pos.1 < 67.0,
            "must leave the shop at floor level, not on the roof y={}",
            pos.1
        );
        assert!(
            pos.2 < 66.0,
            "should walk toward the bed at z=55.5, ended at {pos:?}"
        );
    }

    fn map_named(name: &str) -> BwBlock {
        BwBlock::Map(
            pumpkin_data::Block::from_name(name)
                .unwrap_or_else(|| panic!("{name}"))
                .default_state
                .id
                .as_u16(),
        )
    }

    /// Indoor spawn room: floor doorway south, decorative stairs in the west corner.
    fn spawn_room_with_corner_stairs() -> Arena {
        let mut blocks = FxHashMap::default();
        for x in -8..=8 {
            for z in 54..=72 {
                blocks.insert((x, 40, z), BwBlock::Sandstone);
            }
            for y in 41..=43 {
                blocks.insert((x, y, 72), BwBlock::Sandstone);
            }
        }
        for z in 54..=72 {
            for y in 41..=43 {
                blocks.insert((-8, y, z), BwBlock::Sandstone);
                blocks.insert((8, y, z), BwBlock::Sandstone);
            }
        }
        for x in -8..=8 {
            if (-2..=2).contains(&x) {
                continue;
            }
            for y in 41..=43 {
                blocks.insert((x, y, 54), BwBlock::Sandstone);
            }
        }
        let stairs = map_named("dark_oak_stairs");
        let brick = map_named("stone_bricks");
        for z in 62..=66 {
            blocks.insert((-7, 41, z), stairs);
            blocks.insert((-7, 42, z), brick);
            blocks.insert((7, 41, z), stairs);
            blocks.insert((7, 42, z), brick);
        }
        Arena::new(blocks, 0)
    }

    #[test]
    fn prefers_floor_doorway_over_corner_stairs() {
        let arena = spawn_room_with_corner_stairs();
        let start = (0.5, 41.0, 67.5);
        let dest = (0.5, 41.0, 55.5);
        let path = find_path(
            &arena,
            stand_cell(start.0, start.1, start.2),
            stand_cell(dest.0, dest.1, dest.2),
        );
        assert!(
            path.iter().all(|cell| cell.1 <= 41),
            "A* climbed the corner ledge: {path:?}"
        );
        assert!(
            path.iter().any(|cell| cell.2 <= 58),
            "A* never reached the doorway: {path:?}"
        );
        let mut pos = start;
        let mut vy = 0.0;
        let mut max_y = start.1;
        let mut goal_slot = None;
        let mut cells = Vec::new();
        let mut idx = 0usize;
        let mut placed_at = 0usize;
        for _ in 0..250 {
            let settled = apply_vertical(&arena, pos.0, pos.1, pos.2, vy);
            pos.1 = settled.0;
            vy = settled.1;
            let on_ground = settled.2;
            max_y = max_y.max(pos.1);
            if !on_ground {
                continue;
            }
            let steer = next_steer(
                &arena,
                pos,
                dest,
                &mut goal_slot,
                &mut cells,
                &mut idx,
                &mut placed_at,
                false,
            );
            let Some(step) = choose_step(&arena, pos, steer, 0.28, 0.085, on_ground) else {
                continue;
            };
            if step.jump && jump_clear(&arena, pos.0, pos.1, pos.2) {
                vy = JUMP_VY;
            }
            if !aabb_blocked(&arena, step.x, pos.1, step.z)
                && (step.jump || aabb_ground_y(&arena, step.x, pos.1, step.z).is_some())
            {
                pos.0 = step.x;
                pos.2 = step.z;
            }
        }
        assert!(
            max_y < 41.75,
            "walked onto the corner stairs/ledge max_y={max_y} end={pos:?} path={path:?}"
        );
        assert!(pos.2 < 60.0, "never left through the doorway, end={pos:?}");
    }

    #[test]
    fn does_not_mine_own_wool_around_own_bed() {
        let mut arena = platform(40, 0, 10, 0, 10);
        let bed = (5, 41, 5);
        let wool = (5, 41, 4);
        arena.live.insert(bed, BwBlock::Bed(TeamColor::Red));
        arena.live.insert(wool, BwBlock::Wool(TeamColor::Red));
        arena.player_placed.insert(wool);
        let step = choose_step_for(
            &arena,
            (5.2, 41.0, 3.5),
            (5.2, 41.0, 7.5),
            0.28,
            0.085,
            true,
            Some((TeamColor::Red, bed)),
        );
        assert!(
            step.is_none_or(|s| s.mine.is_none()),
            "teammate mined own bed defense {:?}",
            step.and_then(|s| s.mine)
        );
    }

    #[test]
    fn mines_enemy_wool_in_the_way() {
        let mut arena = platform(40, 0, 10, 0, 10);
        let own_bed = (0, 41, 0);
        let wool = (5, 41, 8);
        arena.live.insert(own_bed, BwBlock::Bed(TeamColor::Blue));
        arena.live.insert(wool, BwBlock::Wool(TeamColor::Red));
        arena.player_placed.insert(wool);
        let step = choose_step_for(
            &arena,
            (5.2, 41.0, 7.5),
            (5.2, 41.0, 9.5),
            0.28,
            0.085,
            true,
            Some((TeamColor::Blue, own_bed)),
        )
        .expect("should step or mine");
        assert_eq!(step.mine, Some(wool));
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
        let step =
            choose_step(&arena, (3.0, 45.0, 0.0), (6.0, 43.0, 0.0), 0.5, 0.085, true).unwrap();
        assert!(step.place.is_none());
        assert!(!step.jump);
        assert!(
            (step.y - 45.0).abs() < 0.01,
            "drop is gravity, not a Y teleport, got y={}",
            step.y
        );
        assert!(step.x > 3.0);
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
        let step = choose_step(
            &arena,
            (2.6, 41.0, 0.0),
            (11.0, 41.0, 0.0),
            0.5,
            0.085,
            true,
        )
        .unwrap();
        assert!(step.place.is_some(), "should place wool over void");
        let pos = step.place.unwrap();
        assert_eq!(pos.1, 40);
    }

    #[test]
    fn builtin_path_reaches_another_island() {
        let (map, mut arena) = crate::map::builtin_map("nav");
        let dest = (map.blue.bed.x, map.blue.bed.y + 1.0, map.blue.bed.z);
        let start = map.red.spawn.xyz();
        let start_d = (start.0 - dest.0).hypot(start.2 - dest.2);
        let pos = follow(&mut arena, start, dest, 4_000);
        let end_d = (pos.0 - dest.0).hypot(pos.2 - dest.2);
        assert!(
            end_d < 8.0,
            "stuck {end_d:.1} from blue bed (started {start_d:.1}) at {pos:?}"
        );
    }

    #[test]
    fn drops_from_a_high_skybridge_toward_dest() {
        let arena = platform(40, 0, 12, 0, 4);
        let step = choose_step(
            &arena,
            (2.5, 70.0, 2.5),
            (10.5, 41.0, 2.5),
            0.4,
            0.085,
            true,
        )
        .unwrap();
        assert!(step.place.is_none(), "must not place a high skybridge");
        assert!(
            (step.y - 70.0).abs() < 0.01,
            "Y is gravity-owned, got y={}",
            step.y
        );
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
        let step =
            choose_step(&arena, (2.5, 41.0, 2.5), (7.5, 41.0, 2.5), 0.5, 0.085, true).unwrap();
        assert!(step.place.is_none());
        assert!(
            !aabb_blocked(&arena, step.x, step.y, step.z),
            "should not walk into the wall column, got {step:?}"
        );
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
        let stand = |team: TeamColor| {
            arena
                .live
                .iter()
                .find(|(_, block)| block.bed_team() == Some(team))
                .map(|(pos, _)| {
                    (
                        f64::from(pos.0) + 0.5,
                        f64::from(pos.1) + 1.0,
                        f64::from(pos.2) + 0.5,
                    )
                })
        };
        let start = stand(TeamColor::Red).unwrap_or(map.red.spawn.xyz());
        let dest = stand(TeamColor::Blue).unwrap_or((
            map.blue.bed.x,
            map.blue.bed.y + 1.0,
            map.blue.bed.z,
        ));
        let start_d = (start.0 - dest.0).hypot(start.2 - dest.2);
        let pos = follow(&mut arena, start, dest, 12_000);
        let end_d = (pos.0 - dest.0).hypot(pos.2 - dest.2);
        assert!(
            pos.1 > f64::from(arena.void_y + 8),
            "anvil path fell into the void at {pos:?} (start_d={start_d:.1} end_d={end_d:.1})"
        );
    }

    #[test]
    fn aabb_rejects_a_body_inside_wool() {
        let mut blocks = FxHashMap::default();
        blocks.insert((0, 40, 0), BwBlock::Sandstone);
        blocks.insert((1, 41, 0), BwBlock::Wool(TeamColor::Red));
        let arena = Arena::new(blocks, 0);
        assert!(aabb_overlaps_solid(&arena, 1.0, 41.0, 0.0));
        assert!(!aabb_overlaps_solid(&arena, 0.5, 41.0, 0.0));
    }

    fn one_bot(arena: Arena, spawn: (f64, f64, f64)) -> BwMatch {
        let (map, _) = crate::map::builtin_map("look");
        let mut cfg = crate::config::BedwarsConfig::default();
        cfg.bot_fill = crate::config::BotFillMode::Off;
        let mut m = BwMatch::new(map, arena, cfg);
        m.add_player(Combatant::new(
            "Looker",
            TeamColor::Red,
            true,
            BotRole::Bridger,
            crate::config::BotDifficulty::Normal,
            spawn,
        ));
        m.players[0].on_ground = true;
        m.players[0].inv.wool = 64;
        m
    }

    #[test]
    fn moving_yaw_matches_displacement() {
        let arena = platform(40, 0, 16, 0, 4);
        let mut m = one_bot(arena, (2.5, 41.0, 2.5));
        let x0 = m.players[0].x;
        let z0 = m.players[0].z;
        move_towards(&mut m, 0, (12.5, 41.0, 2.5), 0.25);
        let dx = m.players[0].x - x0;
        let dz = m.players[0].z - z0;
        assert!(dx.hypot(dz) > 0.05, "should take a walk step");
        let expect = Combatant::minecraft_yaw(dx, dz);
        let err = (m.players[0].yaw - expect).abs();
        assert!(
            err < 8.0 || (err - 360.0).abs() < 8.0,
            "walk yaw {} vs displacement {expect}",
            m.players[0].yaw
        );
        assert!(!m.players[0].sneaking);
        assert!(
            m.players[0].pitch.abs() <= 20.0,
            "walk pitch {}",
            m.players[0].pitch
        );
    }

    #[test]
    fn idle_look_keeps_pitch_level() {
        let arena = platform(40, 0, 8, 0, 8);
        let mut m = one_bot(arena, (4.5, 41.0, 4.5));
        look_idle(&mut m, 0);
        assert!(
            m.players[0].pitch.abs() <= 25.0,
            "idle pitch {}",
            m.players[0].pitch
        );
    }

    #[test]
    fn bridging_sneaks_faces_back_and_is_slow() {
        let mut blocks = FxHashMap::default();
        for z in -1..=1 {
            for x in 0..4 {
                blocks.insert((x, 72, z), BwBlock::Sandstone);
            }
            for x in 12..16 {
                blocks.insert((x, 72, z), BwBlock::Sandstone);
            }
        }
        let arena = Arena::new(blocks, 0);
        let mut m = one_bot(arena, (2.6, 73.0, 0.5));
        let x0 = m.players[0].x;
        let z0 = m.players[0].z;
        for _ in 0..8 {
            move_towards(&mut m, 0, (12.0, 73.0, 0.5), 0.25);
        }
        let dx = m.players[0].x - x0;
        let dz = m.players[0].z - z0;
        assert!(m.players[0].sneaking, "shift-bridge should sneak");
        assert!(
            (m.players[0].pitch - 75.0).abs() < 6.0,
            "bridge pitch {}",
            m.players[0].pitch
        );
        let walk = Combatant::minecraft_yaw(1.0, 0.0);
        let back = {
            let mut y = walk + 180.0;
            y = y.rem_euclid(360.0);
            if y > 180.0 {
                y -= 360.0;
            }
            y
        };
        let err = (m.players[0].yaw - back).abs();
        assert!(
            err < 25.0 || (err - 360.0).abs() < 25.0,
            "bridge yaw {} should face opposite +X travel {back}",
            m.players[0].yaw
        );
        let dist = dx.hypot(dz);
        assert!(
            dist > 0.04,
            "should step forward while bridging, moved {dist}"
        );
        let step = choose_step(
            &m.arena,
            (m.players[0].x, m.players[0].y, m.players[0].z),
            (12.0, 73.0, 0.5),
            0.25,
            0.085,
            true,
        );
        if let Some(step) = step.filter(|s| s.bridge) {
            let span = (step.x - m.players[0].x).hypot(step.z - m.players[0].z);
            assert!(
                span > 0.03 && span <= 0.14,
                "bridge step should be ~1.7 b/s, got {span}"
            );
        }
    }

    fn filled_match() -> BwMatch {
        let (map, arena) = crate::map::builtin_map("plan");
        let mut cfg = crate::config::BedwarsConfig::default();
        cfg.bot_fill = crate::config::BotFillMode::Fill;
        cfg.bot_difficulty = crate::config::BotDifficulty::Hard;
        let mut m = BwMatch::new(map, arena, cfg);
        m.start();
        m
    }

    #[test]
    fn one_bridge_claim_per_team_destination() {
        let mut m = filled_match();
        let red = TeamColor::Red;
        let target = m.map.blue.bed;
        let dest = (target.x, target.y + 1.0, target.z);
        let bots: Vec<usize> = m
            .players
            .iter()
            .enumerate()
            .filter(|(_, p)| p.team == red && p.bot)
            .map(|(i, _)| i)
            .collect();
        assert!(bots.len() >= 2);
        for &i in &bots {
            m.players[i].inv.wool = 64;
            m.players[i].role = BotRole::Bridger;
            m.players[i].home_role = BotRole::Bridger;
            let spawn = m.map.team(red).spawn;
            m.players[i].set_pos(spawn.x, spawn.y, spawn.z);
            m.players[i].on_ground = true;
        }
        for _ in 0..80 {
            for &i in &bots {
                if m.players[i].is_alive() {
                    travel_to(&mut m, i, dest, true);
                }
            }
        }
        let key = dest_key(dest.0, dest.2);
        let owners: Vec<_> = m.plans[red.id() as usize]
            .bridges
            .get(&key)
            .into_iter()
            .map(|c| c.builder)
            .collect();
        assert!(
            owners.len() <= 1,
            "duplicate claims for one dest: {owners:?}"
        );
        let bridging = bots
            .iter()
            .filter(|&&i| {
                m.plans[red.id() as usize]
                    .bridges
                    .get(&key)
                    .is_some_and(|c| c.builder == m.players[i].id)
            })
            .count();
        assert!(bridging <= 1, "two red bots owned the same bridge claim");
    }

    #[test]
    fn builder_fills_shell_then_switches_to_attacker() {
        let mut m = filled_match();
        let red = m
            .players
            .iter()
            .position(|p| p.team == TeamColor::Red)
            .unwrap();
        let bed = m.map.team(TeamColor::Red).bed.block();
        for (i, p) in m.players.iter_mut().enumerate() {
            if i == red {
                p.role = BotRole::Builder;
                p.home_role = BotRole::Builder;
                p.bot = true;
                p.inv.wool = 64;
                p.inv.oak_planks = 32;
                p.inv.end_stone = 32;
                let spawn = m.map.team(TeamColor::Red).spawn;
                p.set_pos(spawn.x, spawn.y, spawn.z);
                p.on_ground = true;
            } else {
                p.bot = false;
                p.set_pos(200.0, 80.0, 200.0);
            }
        }
        let mut idle_streak = 0u32;
        let mut max_idle = 0u32;
        for _ in 0..1_600 {
            let placed = m.players[red].blocks_placed;
            m.tick_once();
            if m.players[red].blocks_placed == placed
                && m.players[red].role == BotRole::Builder
                && m.teams[TeamColor::Red.id() as usize].bed_alive
            {
                idle_streak += 1;
            } else {
                idle_streak = 0;
            }
            max_idle = max_idle.max(idle_streak);
        }
        assert!(
            max_idle <= 80,
            "builder idled {max_idle} ticks while the bed still needed work"
        );
        assert_eq!(m.players[red].role, BotRole::Attacker);
        let covered = bed_defense_cells(&m.arena, bed)
            .iter()
            .filter(|pos| !m.arena.get(**pos).is_air())
            .count();
        assert!(covered >= 6, "layer-1 shell incomplete: {covered}");
    }

    #[test]
    fn builder_switches_when_bed_is_gone() {
        let mut m = filled_match();
        let red = m
            .players
            .iter()
            .position(|p| p.team == TeamColor::Red && p.bot)
            .unwrap();
        m.players[red].home_role = BotRole::Builder;
        m.players[red].role = BotRole::Builder;
        m.teams[TeamColor::Red.id() as usize].bed_alive = false;
        m.tick_once();
        assert_eq!(m.players[red].role, BotRole::Attacker);
    }
}
