//! Batched entity-move packets for packed sieges.
//!
//! Vanilla `ServerEntity.sendChanges` sends one packet per soldier. A 200 vs
//! 200 gate fight would be hundreds of `CUpdateEntityPos` per tick to the
//! watching client. Kingdoms collects those deltas and wraps them in a
//! bundle so the client sees one frame of motion.

use pumpkin_core::entity::EntityBase;
use pumpkin_core::entity::player::Player;
use pumpkin_core::world::World;
use pumpkin_protocol::VarInt;
use pumpkin_protocol::java::client::play::{CBundleDelimiter, CUpdateEntityPos};
use pumpkin_util::math::vector3::Vector3;

use std::sync::Arc;

use crate::faction::Faction;

/// Soldiers this close to a viewer are packed into one bundle (vanilla 20 Hz).
const BATCH_RANGE: f64 = 48.0;
const BATCH_RANGE_SQ: f64 = BATCH_RANGE * BATCH_RANGE;

/// Vanilla `VecDeltaCodec.encode`: Java `Math.round` on the 1/4096 grid.
fn encode_pos(value: f64) -> i64 {
    (value * 4096.0 + 0.5).floor() as i64
}

fn packed_delta(from: Vector3<f64>, to: Vector3<f64>) -> Option<Vector3<i16>> {
    match (
        i16::try_from(encode_pos(to.x) - encode_pos(from.x)),
        i16::try_from(encode_pos(to.y) - encode_pos(from.y)),
        i16::try_from(encode_pos(to.z) - encode_pos(from.z)),
    ) {
        (Ok(x), Ok(y), Ok(z)) if x != 0 || y != 0 || z != 0 => Some(Vector3::new(x, y, z)),
        _ => None,
    }
}

struct PendingMove {
    entity_id: i32,
    delta: Vector3<i16>,
    on_ground: bool,
    pos: Vector3<f64>,
    x: f64,
    z: f64,
}

/// Send nearby soldier moves as one bundle per watching player, then stamp
/// `last_sent_pos` so the vanilla tracker does not send the same delta again.
pub fn flush_soldier_moves(world: &World, entities: &[Arc<dyn EntityBase>]) {
    flush_soldier_bases(
        world,
        entities.iter().map(|entity| entity.get_entity()),
        entities.len(),
    );
}

/// Same as [`flush_soldier_moves`] without cloning the entity arcs.
pub fn flush_snapshot_moves(world: &World, snapshots: &[(Arc<dyn EntityBase>, Faction)]) {
    flush_soldier_bases(
        world,
        snapshots.iter().map(|(entity, _)| entity.get_entity()),
        snapshots.len(),
    );
}

fn flush_soldier_bases<'a>(
    world: &World,
    entities: impl IntoIterator<Item = &'a pumpkin_core::entity::Entity>,
    hint: usize,
) {
    let players = world.players.load();
    if players.is_empty() || hint == 0 {
        return;
    }
    let mut pending: Vec<PendingMove> = Vec::new();
    let mut touched: Vec<&'a pumpkin_core::entity::Entity> = Vec::new();
    for base in entities {
        let pos = base.pos.load();
        let last = base.last_sent_pos.load();
        let Some(delta) = packed_delta(last, pos) else {
            continue;
        };
        pending.push(PendingMove {
            entity_id: base.entity_id,
            delta,
            on_ground: base.on_ground.load(std::sync::atomic::Ordering::Relaxed),
            pos,
            x: pos.x,
            z: pos.z,
        });
        touched.push(base);
    }
    if pending.is_empty() {
        return;
    }
    for player in players.iter() {
        send_bundle_to(player, &pending);
    }
    for (base, mv) in touched.iter().zip(pending.iter()) {
        base.last_sent_pos.store(mv.pos);
    }
}

fn send_bundle_to(player: &Player, pending: &[PendingMove]) {
    let pos = player.living_entity.entity.pos.load();
    let mut n = 0u32;
    for mv in pending {
        let dx = mv.x - pos.x;
        let dz = mv.z - pos.z;
        if dx * dx + dz * dz <= BATCH_RANGE_SQ {
            n += 1;
        }
    }
    if n == 0 {
        return;
    }
    if n > 1 {
        player.try_send_client_packet(&CBundleDelimiter);
    }
    for mv in pending {
        let dx = mv.x - pos.x;
        let dz = mv.z - pos.z;
        if dx * dx + dz * dz > BATCH_RANGE_SQ {
            continue;
        }
        player.try_send_client_packet(&CUpdateEntityPos::new(
            VarInt(mv.entity_id),
            mv.delta,
            mv.on_ground,
        ));
    }
    if n > 1 {
        player.try_send_client_packet(&CBundleDelimiter);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packed_delta_skips_sub_step_noise() {
        let a = Vector3::new(10.0, 64.0, 10.0);
        assert!(packed_delta(a, a).is_none());
        let b = Vector3::new(10.5, 64.0, 10.0);
        let d = packed_delta(a, b).expect("half-block step");
        assert!(d.x > 0);
        assert_eq!(d.y, 0);
        assert_eq!(d.z, 0);
    }

    #[test]
    fn encode_matches_vanilla_round() {
        assert_eq!(encode_pos(0.0), 0);
        assert_eq!(encode_pos(1.0), 4096);
        assert_eq!(encode_pos(-1.0), -4096);
    }
}
