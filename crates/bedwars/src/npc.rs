//! Item shop and team upgrades villagers at every base.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use pumpkin_core::entity::mob::Mob;
use pumpkin_core::entity::passive::villager::VillagerEntity;
use pumpkin_core::entity::{Entity, EntityBase};
use pumpkin_core::world::World;
use pumpkin_data::entity::EntityType;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;

use crate::map::MapConfig;
use crate::team::TeamColor;

pub const TAG_SHOP: &str = "bedwars:shop";
pub const TAG_UPGRADES: &str = "bedwars:upgrades";

#[derive(Debug, Clone, Copy)]
pub struct NpcAnchor {
    pub entity_id: i32,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub yaw: f32,
}

pub fn spawn_shopkeepers(world: &Arc<World>, map: &MapConfig) -> Vec<NpcAnchor> {
    let mut anchors = Vec::with_capacity(8);
    for color in TeamColor::ALL {
        let shop = map.team(color).shop;
        let spawn = map.team(color).spawn;
        let shop_yaw = map
            .team(color)
            .shop_yaw
            .unwrap_or_else(|| yaw_towards(shop.x, shop.z, spawn.x, spawn.z));
        anchors.push(spawn_named(
            world,
            Vector3::new(shop.x, shop.y, shop.z),
            shop_yaw,
            format!("Item Shop [{}]", color.name()),
            TAG_SHOP,
        ));
        let up = map.team(color).upgrades;
        let up_yaw = map
            .team(color)
            .upgrades_yaw
            .unwrap_or_else(|| yaw_towards(up.x, up.z, spawn.x, spawn.z));
        anchors.push(spawn_named(
            world,
            Vector3::new(up.x, up.y, up.z),
            up_yaw,
            format!("Team Upgrades [{}]", color.name()),
            TAG_UPGRADES,
        ));
    }
    anchors
}

fn spawn_named(
    world: &Arc<World>,
    pos: Vector3<f64>,
    yaw: f32,
    name: String,
    tag: &str,
) -> NpcAnchor {
    let entity = Entity::new(world.clone(), pos, &EntityType::VILLAGER);
    entity.set_rotation(yaw, 0.0);
    entity.set_invulnerable(true);
    entity.set_silent(true);
    entity.no_physics.store(true, Ordering::Relaxed);
    entity.has_no_gravity.store(true, Ordering::Relaxed);
    entity.velocity.store(Vector3::new(0.0, 0.0, 0.0));
    let villager = VillagerEntity::new(entity);
    villager.get_mob_entity().set_no_ai(true);
    villager.get_mob_entity().set_director_driven(true);
    villager
        .get_entity()
        .set_custom_name(TextComponent::text(name));
    villager.get_entity().set_custom_name_visible(true);
    let _ = villager.get_entity().add_scoreboard_tag(tag);
    let id = villager.get_entity().entity_id;
    let base: Arc<dyn EntityBase> = villager as Arc<dyn EntityBase>;
    let _ = world.spawn_entity(base);
    NpcAnchor {
        entity_id: id,
        x: pos.x,
        y: pos.y,
        z: pos.z,
        yaw,
    }
}

pub fn despawn_shopkeepers(world: &World, anchors: &mut Vec<NpcAnchor>) {
    let mut ids: Vec<i32> = anchors.iter().map(|a| a.entity_id).collect();
    for entity in world.entities.load().iter() {
        let base = entity.get_entity();
        if is_shop(base) || is_upgrades(base) {
            ids.push(base.entity_id);
        }
    }
    ids.sort_unstable();
    ids.dedup();
    remove_entity_ids(world, &ids);
    anchors.clear();
}

fn remove_entity_ids(world: &World, ids: &[i32]) {
    if ids.is_empty() {
        return;
    }
    world.broadcast_packet_all(&pumpkin_protocol::java::client::play::CRemoveEntities::new(
        &ids.iter()
            .map(|&id| pumpkin_protocol::codec::var_int::VarInt(id))
            .collect::<Vec<_>>(),
    ));
    for id in ids {
        if let Some(entity) = world.get_entity_by_id(*id) {
            entity.get_entity().remove();
        }
    }
}

/// Snap every shopkeeper back to its pad: no wander, no velocity, face inward.
pub fn tick_lock(world: &World, anchors: &[NpcAnchor]) {
    for anchor in anchors {
        let Some(entity) = world.get_entity_by_id(anchor.entity_id) else {
            continue;
        };
        let base = entity.get_entity();
        if let Some(mob) = entity.get_mob() {
            mob.get_mob_entity().set_no_ai(true);
            mob.get_mob_entity().set_director_driven(true);
        }
        base.set_invulnerable(true);
        base.no_physics.store(true, Ordering::Relaxed);
        base.has_no_gravity.store(true, Ordering::Relaxed);
        base.velocity.store(Vector3::new(0.0, 0.0, 0.0));
        let pos = Vector3::new(anchor.x, anchor.y, anchor.z);
        base.teleport(pos, Some(anchor.yaw), Some(0.0), world);
    }
}

#[must_use]
pub fn yaw_towards(from_x: f64, from_z: f64, to_x: f64, to_z: f64) -> f32 {
    crate::player::Combatant::minecraft_yaw(to_x - from_x, to_z - from_z)
}

pub fn is_shop(entity: &pumpkin_core::entity::Entity) -> bool {
    entity
        .scoreboard_tags
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(TAG_SHOP)
}

pub fn is_upgrades(entity: &pumpkin_core::entity::Entity) -> bool {
    entity
        .scoreboard_tags
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .contains(TAG_UPGRADES)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaw_faces_the_target() {
        let yaw = yaw_towards(0.0, 0.0, 0.0, 1.0);
        assert!(yaw.abs() < 1.0, "looking +Z, got {yaw}");
        let yaw = yaw_towards(0.0, 0.0, 1.0, 0.0);
        assert!(
            (yaw + 90.0).abs() < 1.0,
            "looking +X should be -90, got {yaw}"
        );
    }
}
