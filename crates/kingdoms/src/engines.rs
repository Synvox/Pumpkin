//! Trebuchets, assault ladders, and siege towers.
//!
//! Camp trebuchets throw cobble along a parabola at the threatened wall.
//! The director fires on a cadence; a player at the anvil (or `/kingdom fire`)
//! can loose a shot too. Impacts punch holes that builders later repair.
//! Ladder crews and a moving siege tower raise climbable ladders on the
//! outer face so raiders are not stuck at the gate.

use pumpkin_core::entity::Entity;
use pumpkin_core::entity::EntityBase;
use pumpkin_core::entity::decoration::display::BlockDisplayEntity;
use pumpkin_core::world::World;
use pumpkin_data::Block;
use pumpkin_data::block_properties::{HorizontalFacing, LadderLikeProperties};
use pumpkin_data::entity::EntityType;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use std::sync::Arc;

use crate::geom::Rect;
use crate::scene::ScenePost;
use crate::siege::WALL_WALK_LIFT;

/// Gravity in blocks per tick² for the cobble arc.
pub const TREB_GRAVITY: f64 = 0.08;
/// Ticks the shot spends in the air.
pub const TREB_FLIGHT: u32 = 40;
/// Director looses at most one shot this often.
pub const TREB_PERIOD: u32 = 80;
const IMPACT_RADIUS: i32 = 1;
const IMPACT_DEPTH: i32 = 4;
const LADDER_HEIGHT: i32 = WALL_WALK_LIFT;
const TOWER_STEP: f64 = 0.12;
/// Block-display parts spawned per town tick (the 8-part dump was a 200 ms hitch).
pub const ENGINE_PARTS_PER_TICK: usize = 2;
/// Attackers bring at most this many crewed rams + trebuchets.
pub const ENGINE_CAP: u8 = 2;
/// Hit points. Sallying defenders wreck the frame; crew keep it firing.
pub const TREB_MAX_HP: f32 = 60.0;
/// Damage applied per nearby defender each trebuchet tick.
pub const TREB_DAMAGE_PER_DEFENDER: f32 = 0.8;
const TREB_CREW_MIN: u32 = 2;

/// One wall block the cobble cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PunchHit {
    pub x: i32,
    pub y: i32,
    pub z: i32,
    pub was: u16,
}

/// True when the column is the keep / inner bailey, which trebuchets must not touch.
#[must_use]
pub fn punch_column_allowed(x: i32, z: i32, keep: Rect) -> bool {
    !keep.contains(x, z)
}

/// Chests, barrels, and beds stay put even on a wall column.
#[must_use]
pub fn is_protected_block(block: &Block) -> bool {
    block.id == Block::CHEST.id
        || block.id == Block::TRAPPED_CHEST.id
        || block.id == Block::BARREL.id
        || block.id == Block::ENDER_CHEST.id
        || block.name.ends_with("_bed")
}

/// One flying cobble (a block-display entity).
#[derive(Clone, Debug)]
pub struct TrebShot {
    pub part: i32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    pub age: u32,
    pub target_y: f64,
    pub explosive: bool,
}

/// Covered ladder tower that walks to the wall.
#[derive(Clone, Debug)]
pub struct SiegeTower {
    pub parts: Vec<i32>,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub arrived: bool,
}

/// Villager-crewed siege-camp trebuchet (block displays, same palette as the stamp).
#[derive(Clone, Debug)]
pub struct CrewedTrebuchet {
    pub parts: Vec<i32>,
    pub hp: f32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub destroyed: bool,
}

impl CrewedTrebuchet {
    #[must_use]
    pub fn post(&self) -> ScenePost {
        ScenePost::new(self.x.floor() as i32, self.z.floor() as i32)
    }
}

/// Compact camp-trebuchet look: mast, cobble counterweight, fence arm, lantern.
#[must_use]
pub fn trebuchet_part_offsets() -> [(f64, f64, f64, &'static Block); 9] {
    [
        (0.0, 0.0, 0.0, &Block::DARK_OAK_LOG),
        (0.0, 1.0, 0.0, &Block::DARK_OAK_LOG),
        (0.0, 2.0, 0.0, &Block::DARK_OAK_LOG),
        (0.0, 3.0, 0.0, &Block::DARK_OAK_LOG),
        (-1.0, 1.0, 0.0, &Block::OAK_PLANKS),
        (-1.0, 2.0, 0.0, &Block::COBBLESTONE),
        (1.0, 3.0, 0.0, &Block::DARK_OAK_FENCE),
        (1.0, 4.0, 0.0, &Block::DARK_OAK_FENCE),
        (0.0, 5.0, 0.0, &Block::LANTERN),
    ]
}

/// Empty crewed trebuchet at `origin`; parts are appended a few per tick.
#[must_use]
pub fn empty_trebuchet(origin: Vector3<f64>) -> CrewedTrebuchet {
    CrewedTrebuchet {
        parts: Vec::new(),
        hp: TREB_MAX_HP,
        x: origin.x,
        y: origin.y,
        z: origin.z,
        destroyed: false,
    }
}

/// True when every display part has been spawned.
#[must_use]
pub fn trebuchet_complete(treb: &CrewedTrebuchet) -> bool {
    treb.parts.len() >= trebuchet_part_offsets().len()
}

/// Spawn up to `budget` remaining trebuchet displays. Returns how many were added.
pub fn append_trebuchet_parts(
    world: &Arc<World>,
    treb: &mut CrewedTrebuchet,
    budget: usize,
) -> usize {
    if budget == 0 || treb.destroyed {
        return 0;
    }
    let mut added = 0usize;
    let offsets = trebuchet_part_offsets();
    while treb.parts.len() < offsets.len() && added < budget {
        let (dx, dy, dz, block) = offsets[treb.parts.len()];
        let pos = Vector3::new(treb.x + dx, treb.y + dy, treb.z + dz);
        let entity = Entity::new(world.clone(), pos, &EntityType::BLOCK_DISPLAY);
        let display = BlockDisplayEntity::new(entity);
        display.set_block_state(i32::from(block.default_state.id.as_u16()));
        display.display.set_teleport_duration(2);
        let id = display.get_entity().entity_id;
        if world.spawn_entity(display) {
            treb.parts.push(id);
        } else {
            break;
        }
        added += 1;
    }
    added
}

/// Remove trebuchet display entities.
pub fn destroy_trebuchet(world: &World, treb: &mut CrewedTrebuchet) {
    for id in treb.parts.drain(..) {
        if let Some(e) = world.get_entity_by_id(id) {
            e.get_entity().remove();
        }
    }
    treb.destroyed = true;
    treb.hp = 0.0;
    tracing::info!(
        "kingdoms trebuchet destroyed x={:.1} z={:.1}",
        treb.x,
        treb.z
    );
}

/// Chip HP. Returns true when the frame just died.
#[must_use]
pub fn tick_crewed_trebuchet(hp: f32, defenders_near: u32) -> f32 {
    hp - TREB_DAMAGE_PER_DEFENDER * defenders_near as f32
}

/// Crewed frame can loose when two sappers stand at the keel.
#[must_use]
pub fn trebuchet_can_fire(destroyed: bool, crew_near: u32) -> bool {
    !destroyed && crew_near >= TREB_CREW_MIN
}

/// `(ram, trebuchet)` for this raid size. Cap is [`ENGINE_CAP`].
#[must_use]
pub fn engines_for_raid(raiders: u16) -> (bool, bool) {
    if raiders < 8 {
        (false, false)
    } else if raiders < 12 {
        (true, false)
    } else {
        (true, true)
    }
}

/// Horizontal and vertical speed that lands `from` on `to` after `ticks`.
#[must_use]
pub fn aim_arc(
    from: (f64, f64, f64),
    to: (f64, f64, f64),
    ticks: f64,
    gravity: f64,
) -> (f64, f64, f64) {
    let t = ticks.max(1.0);
    let vx = (to.0 - from.0) / t;
    let vz = (to.2 - from.2) / t;
    let vy = (to.1 - from.1) / t + 0.5 * gravity * (t - 1.0);
    (vx, vy, vz)
}

/// Next position after one tick of the arc.
#[must_use]
pub fn step_arc(
    x: f64,
    y: f64,
    z: f64,
    vx: f64,
    vy: f64,
    vz: f64,
    gravity: f64,
) -> (f64, f64, f64, f64) {
    (x + vx, y + vy, z + vz, vy - gravity)
}

/// True when the shot has reached the wall height or timed out.
#[must_use]
pub fn shot_done(age: u32, y: f64, target_y: f64, flight: u32) -> bool {
    age >= flight || y <= target_y
}

/// Spawn a cobble display at `origin` aimed at `target`.
///
/// `visible` is the display entity. A far shot still flies and punches; spawning
/// the cobble at an unloaded camp was the 700 ms first-town engines hitch.
pub fn fire_trebuchet(
    world: &Arc<World>,
    origin: Vector3<f64>,
    target: Vector3<f64>,
    visible: bool,
) -> TrebShot {
    fire_trebuchet_kind(world, origin, target, visible, false)
}

/// Same as [`fire_trebuchet`], optionally an exploding barrel.
pub fn fire_trebuchet_kind(
    world: &Arc<World>,
    origin: Vector3<f64>,
    target: Vector3<f64>,
    visible: bool,
    explosive: bool,
) -> TrebShot {
    let (vx, vy, vz) = aim_arc(
        (origin.x, origin.y, origin.z),
        (target.x, target.y, target.z),
        f64::from(TREB_FLIGHT),
        TREB_GRAVITY,
    );
    let shot_block = if explosive {
        &Block::BARREL
    } else {
        &Block::COBBLESTONE
    };
    let part = if visible {
        let entity = Entity::new(world.clone(), origin, &EntityType::BLOCK_DISPLAY);
        let display = BlockDisplayEntity::new(entity);
        display.set_block_state(i32::from(shot_block.default_state.id.as_u16()));
        display.display.set_teleport_duration(1);
        let id = display.get_entity().entity_id;
        if world.spawn_entity(display) { id } else { -1 }
    } else {
        -1
    };
    TrebShot {
        part,
        x: origin.x,
        y: origin.y,
        z: origin.z,
        vx,
        vy,
        vz,
        age: 0,
        target_y: target.y,
        explosive,
    }
}

/// Advance the shot. On impact, punch a hole in solid wall blocks.
pub fn tick_shot(world: &Arc<World>, shot: &mut TrebShot, keep: Rect) -> Option<Vec<PunchHit>> {
    let (x, y, z, vy) = step_arc(
        shot.x,
        shot.y,
        shot.z,
        shot.vx,
        shot.vy,
        shot.vz,
        TREB_GRAVITY,
    );
    shot.x = x;
    shot.y = y;
    shot.z = z;
    shot.vy = vy;
    shot.age = shot.age.saturating_add(1);
    if shot.part >= 0
        && let Some(e) = world.get_entity_by_id(shot.part)
    {
        e.get_entity().set_pos(Vector3::new(x, y, z));
    }
    if !shot_done(shot.age, shot.y, shot.target_y, TREB_FLIGHT) {
        return None;
    }
    if shot.explosive {
        despawn_shot(world, shot);
        let top = shot.target_y.floor() as i32;
        let hits = collect_punch_hits_r(
            world,
            shot.x.floor() as i32,
            shot.z.floor() as i32,
            keep,
            top,
            IMPACT_RADIUS + crate::blast::BARREL_EXTRA_RADIUS,
            IMPACT_DEPTH + crate::blast::BARREL_EXTRA_DEPTH,
        );
        tracing::info!(
            x = shot.x,
            z = shot.z,
            cleared = hits.len(),
            "kingdoms barrel trebuchet impact"
        );
        return Some(hits);
    }
    let top = shot.target_y.floor() as i32;
    let hits = collect_punch_hits_r(
        world,
        shot.x.floor() as i32,
        shot.z.floor() as i32,
        keep,
        top,
        IMPACT_RADIUS,
        IMPACT_DEPTH,
    );
    despawn_shot(world, shot);
    tracing::info!(
        x = shot.x,
        z = shot.z,
        cleared = hits.len(),
        "kingdoms trebuchet impact"
    );
    Some(hits)
}

fn despawn_shot(world: &World, shot: &TrebShot) {
    if shot.part >= 0
        && let Some(e) = world.get_entity_by_id(shot.part)
    {
        e.get_entity().remove();
    }
}

/// Blocks the cobble would clear. Writes happen later, a few per tick.
/// `top_y` is the aimed wall height; do not noise-sample the column here.
#[must_use]
pub fn collect_punch_hits(world: &World, x: i32, z: i32, keep: Rect, top_y: i32) -> Vec<PunchHit> {
    collect_punch_hits_r(world, x, z, keep, top_y, IMPACT_RADIUS, IMPACT_DEPTH)
}

/// Same as [`collect_punch_hits`] with an explicit radius and depth.
#[must_use]
pub fn collect_punch_hits_r(
    world: &World,
    x: i32,
    z: i32,
    keep: Rect,
    top_y: i32,
    radius: i32,
    depth: i32,
) -> Vec<PunchHit> {
    let mut hits = Vec::new();
    for dz in -radius..=radius {
        for dx in -radius..=radius {
            let cx = x + dx;
            let cz = z + dz;
            if !punch_column_allowed(cx, cz, keep) {
                continue;
            }
            for dy in -depth..=0 {
                let pos = BlockPos::new(cx, top_y + dy, cz);
                if !world.is_loaded(&pos) {
                    continue;
                }
                let (block, state) = world.get_block_and_state(&pos);
                if is_protected_block(block) || !state.is_solid() {
                    continue;
                }
                hits.push(PunchHit {
                    x: cx,
                    y: pos.0.y,
                    z: cz,
                    was: state.id.as_u16(),
                });
            }
        }
    }
    hits
}

/// Replace one punched block with air. Returns whether the world changed.
pub fn apply_punch_hit(world: &Arc<World>, hit: PunchHit) -> bool {
    let pos = BlockPos::new(hit.x, hit.y, hit.z);
    if !world.is_loaded(&pos) {
        return false;
    }
    let state = world.get_block_state(&pos);
    if !state.is_solid() {
        return false;
    }
    world.set_block_state(
        &pos,
        Block::AIR.default_state.id,
        crate::siege::SIEGE_PLACE_FLAGS,
    );
    true
}

/// Put ladders on the outer face of a wall column, camp-side.
pub fn place_assault_ladders(
    world: &Arc<World>,
    wall: ScenePost,
    camp: ScenePost,
    floor_y: i32,
) -> u32 {
    let mut fx = (camp.x - wall.x).signum();
    let mut fz = (camp.z - wall.z).signum();
    if fx == 0 && fz == 0 {
        fz = 1;
    } else if fx.abs() >= fz.abs() {
        fz = 0;
    } else {
        fx = 0;
    }
    let lx = wall.x + fx;
    let lz = wall.z + fz;
    let mut placed = 0u32;
    for dy in 1..=LADDER_HEIGHT {
        if placed >= 2 {
            break;
        }
        let pos = BlockPos::new(lx, floor_y + dy, lz);
        if !world.is_loaded(&pos) {
            continue;
        }
        let (block, _) = world.get_block_and_state(&pos);
        if block.id != Block::AIR.id && block.id != Block::LADDER.id {
            continue;
        }
        if block.id == Block::LADDER.id {
            continue;
        }
        world.set_block_state(&pos, ladder_facing(fx, fz), crate::siege::SIEGE_PLACE_FLAGS);
        placed += 1;
    }
    if placed > 0 {
        tracing::info!(x = lx, z = lz, placed, "kingdoms assault ladders raised");
    }
    placed
}

/// Knock up to `budget` ladder blocks off the outer face. Returns how many went.
pub fn topple_assault_ladders(
    world: &Arc<World>,
    wall: ScenePost,
    camp: ScenePost,
    floor_y: i32,
    budget: u32,
) -> u32 {
    if budget == 0 {
        return 0;
    }
    let mut fx = (camp.x - wall.x).signum();
    let mut fz = (camp.z - wall.z).signum();
    if fx == 0 && fz == 0 {
        fz = 1;
    } else if fx.abs() >= fz.abs() {
        fz = 0;
    } else {
        fx = 0;
    }
    let lx = wall.x + fx;
    let lz = wall.z + fz;
    let mut cleared = 0u32;
    for dy in (1..=LADDER_HEIGHT).rev() {
        if cleared >= budget {
            break;
        }
        let pos = BlockPos::new(lx, floor_y + dy, lz);
        if !world.is_loaded(&pos) {
            continue;
        }
        let (block, _) = world.get_block_and_state(&pos);
        if block.id != Block::LADDER.id {
            continue;
        }
        world.set_block_state(
            &pos,
            Block::AIR.default_state.id,
            crate::siege::SIEGE_PLACE_FLAGS,
        );
        cleared += 1;
    }
    if cleared > 0 {
        tracing::info!(x = lx, z = lz, cleared, "kingdoms assault ladders toppled");
    }
    cleared
}

fn ladder_facing(fx: i32, fz: i32) -> pumpkin_data::BlockStateId {
    let facing = match (fx.signum(), fz.signum()) {
        (1, _) => HorizontalFacing::East,
        (-1, _) => HorizontalFacing::West,
        (_, 1) => HorizontalFacing::South,
        _ => HorizontalFacing::North,
    };
    LadderLikeProperties {
        facing,
        waterlogged: false,
    }
    .to_state_id(&Block::LADDER)
}

fn tower_offsets() -> [(f64, f64, f64, &'static Block); 8] {
    [
        (0.0, 0.0, 0.0, &Block::DARK_OAK_LOG),
        (0.0, 1.0, 0.0, &Block::DARK_OAK_FENCE),
        (0.0, 2.0, 0.0, &Block::DARK_OAK_FENCE),
        (0.0, 3.0, 0.0, &Block::DARK_OAK_FENCE),
        (0.0, 4.0, 0.0, &Block::DARK_OAK_FENCE),
        (0.0, 5.0, 0.0, &Block::OAK_SLAB),
        (1.0, 1.0, 0.0, &Block::LADDER),
        (-1.0, 1.0, 0.0, &Block::LADDER),
    ]
}

/// Empty tower at `origin`; parts are appended a few per tick.
#[must_use]
pub fn empty_tower(origin: Vector3<f64>) -> SiegeTower {
    SiegeTower {
        parts: Vec::new(),
        x: origin.x,
        y: origin.y,
        z: origin.z,
        arrived: false,
    }
}

/// True when every display part has been spawned.
#[must_use]
pub fn tower_complete(tower: &SiegeTower) -> bool {
    tower.parts.len() >= tower_offsets().len()
}

/// Spawn up to `budget` remaining tower displays. Returns how many were added.
pub fn append_tower_parts(world: &Arc<World>, tower: &mut SiegeTower, budget: usize) -> usize {
    if budget == 0 {
        return 0;
    }
    let mut added = 0usize;
    let offsets = tower_offsets();
    while tower.parts.len() < offsets.len() && added < budget {
        let (dx, dy, dz, block) = offsets[tower.parts.len()];
        let pos = Vector3::new(tower.x + dx, tower.y + dy, tower.z + dz);
        let entity = Entity::new(world.clone(), pos, &EntityType::BLOCK_DISPLAY);
        let display = BlockDisplayEntity::new(entity);
        display.set_block_state(i32::from(block.default_state.id.as_u16()));
        display.display.set_teleport_duration(2);
        let id = display.get_entity().entity_id;
        if world.spawn_entity(display) {
            tower.parts.push(id);
        } else {
            break;
        }
        added += 1;
    }
    added
}

/// Spawn a walking siege tower at `origin`.
pub fn spawn_tower(world: &Arc<World>, origin: Vector3<f64>) -> SiegeTower {
    let mut tower = empty_tower(origin);
    append_tower_parts(world, &mut tower, usize::MAX);
    tracing::info!(
        x = origin.x,
        z = origin.z,
        parts = tower.parts.len(),
        "kingdoms siege tower spawned"
    );
    tower
}

/// Push the tower toward `dest`. Returns true once it is against the wall.
///
/// `visible` updates display entities. Far towns still march the origin so
/// arrival and ladders stay on schedule without a tracker hitch.
pub fn tick_tower(world: &World, tower: &mut SiegeTower, dest: ScenePost, visible: bool) -> bool {
    if tower.arrived {
        return true;
    }
    let dx = f64::from(dest.x) + 0.5 - tower.x;
    let dz = f64::from(dest.z) + 0.5 - tower.z;
    let dist = dx.hypot(dz);
    if dist < 4.0 {
        tower.arrived = true;
        return true;
    }
    let step = TOWER_STEP.min(dist);
    tower.x += dx / dist * step;
    tower.z += dz / dist * step;
    if !visible {
        return false;
    }
    for (i, id) in tower.parts.iter().enumerate() {
        let Some(&(ox, oy, oz, _)) = tower_offsets().get(i) else {
            continue;
        };
        if let Some(e) = world.get_entity_by_id(*id) {
            e.get_entity()
                .set_pos(Vector3::new(tower.x + ox, tower.y + oy, tower.z + oz));
        }
    }
    false
}

/// Remove tower display entities.
pub fn destroy_tower(world: &World, tower: &mut SiegeTower) {
    for id in tower.parts.drain(..) {
        if let Some(e) = world.get_entity_by_id(id) {
            e.get_entity().remove();
        }
    }
}

/// True when `pos` is within `range` of a trebuchet post.
#[must_use]
pub fn near_controls(pos: Vector3<f64>, posts: &[ScenePost], range: f64) -> bool {
    posts
        .iter()
        .any(|p| (pos.x - f64::from(p.x)).hypot(pos.z - f64::from(p.z)) <= range)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arc_lands_on_the_wall_after_flight_ticks() {
        let from = (0.0, 80.0, 0.0);
        let to = (40.0, 86.0, 10.0);
        let (vx, vy, vz) = aim_arc(from, to, f64::from(TREB_FLIGHT), TREB_GRAVITY);
        let mut x = from.0;
        let mut y = from.1;
        let mut z = from.2;
        let mut speed_y = vy;
        for _ in 0..TREB_FLIGHT {
            let next = step_arc(x, y, z, vx, speed_y, vz, TREB_GRAVITY);
            x = next.0;
            y = next.1;
            z = next.2;
            speed_y = next.3;
        }
        assert!((x - to.0).abs() < 0.01, "x {x} vs {}", to.0);
        assert!((z - to.2).abs() < 0.01, "z {z} vs {}", to.2);
        assert!((y - to.1).abs() < 0.01, "y {y} vs {}", to.1);
    }

    #[test]
    fn shot_done_when_below_target_or_timed_out() {
        assert!(shot_done(TREB_FLIGHT, 90.0, 80.0, TREB_FLIGHT));
        assert!(shot_done(10, 79.0, 80.0, TREB_FLIGHT));
        assert!(!shot_done(10, 90.0, 80.0, TREB_FLIGHT));
    }

    #[test]
    fn tower_has_climb_face() {
        assert!(
            tower_offsets()
                .iter()
                .any(|(_, _, _, b)| b.id == Block::LADDER.id)
        );
        assert_eq!(ENGINE_PARTS_PER_TICK, 2);
        assert!(tower_offsets().len() > ENGINE_PARTS_PER_TICK);
        let empty = empty_tower(Vector3::new(0.0, 64.0, 0.0));
        assert!(!tower_complete(&empty));
    }

    #[test]
    fn trebuchet_skips_keep_and_loot_blocks() {
        let keep = Rect::new(10, 10, 20, 20);
        assert!(!punch_column_allowed(12, 15, keep));
        assert!(punch_column_allowed(0, 0, keep));
        assert!(punch_column_allowed(21, 15, keep));
        assert!(is_protected_block(&Block::CHEST));
        assert!(is_protected_block(&Block::TRAPPED_CHEST));
        assert!(is_protected_block(&Block::BARREL));
        assert!(is_protected_block(&Block::WHITE_BED));
        assert!(is_protected_block(&Block::RED_BED));
        assert!(!is_protected_block(&Block::STONE_BRICKS));
        assert!(!is_protected_block(&Block::COBBLESTONE));
        assert!(!is_protected_block(&Block::LADDER));
    }

    #[test]
    fn raid_brings_one_or_two_crewed_engines() {
        assert_eq!(engines_for_raid(4), (false, false));
        assert_eq!(engines_for_raid(8), (true, false));
        assert_eq!(engines_for_raid(16), (true, true));
        assert_eq!(ENGINE_CAP, 2);
        assert_eq!(trebuchet_part_offsets().len(), 9);
        assert!(trebuchet_part_offsets().len() > ENGINE_PARTS_PER_TICK);
        let empty = empty_trebuchet(Vector3::new(0.0, 64.0, 0.0));
        assert!(!trebuchet_complete(&empty));
        assert_eq!(empty.hp, TREB_MAX_HP);
        assert!(trebuchet_can_fire(false, 2));
        assert!(!trebuchet_can_fire(false, 1));
        assert!(!trebuchet_can_fire(true, 4));
        let hp = tick_crewed_trebuchet(TREB_MAX_HP, 2);
        assert!((hp - (TREB_MAX_HP - 2.0 * TREB_DAMAGE_PER_DEFENDER)).abs() < f32::EPSILON);
        assert!(tick_crewed_trebuchet(1.0, 4) <= 0.0);
        assert_eq!(crate::blast::BARREL_EXTRA_RADIUS, 1);
        assert_eq!(crate::blast::BARREL_EXTRA_DEPTH, 1);
    }
}
