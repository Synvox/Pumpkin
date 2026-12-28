//! Bots as visible player entities: tab list, player model, equipment, swing.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use pumpkin_core::entity::living::LivingEntity;
use pumpkin_core::entity::{Entity, EntityBase};
use pumpkin_core::world::World;
use pumpkin_data::entity::{EntityPose, EntityType};
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::{
    CHeadRot, CPlayerInfoUpdate, CRemoveEntities, CRemovePlayerInfo, CSwingArm, Player,
    PlayerAction, PlayerInfoFlags,
};
use pumpkin_util::GameMode;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;
use uuid::Uuid;

use crate::game::BwMatch;
use crate::player::Combatant;

#[derive(Default)]
pub struct BotPresence {
    pub entities: HashMap<Uuid, i32>,
}

pub fn spawn_bots(world: &Arc<World>, m: &BwMatch, presence: &mut BotPresence) {
    // A second `/bw start` (or a start after `/bw map`) used to keep leftover PLAYER
    // puppets. `World::add_entity_silent` then dropped the new spawn as a duplicate UUID
    // while `spawn_entity` still returned true, so the tab list filled and the models did not.
    despawn_bots(world, presence);
    for bot in m.players.iter().filter(|p| p.bot) {
        announce_tab(world, bot);
        let pos = Vector3::new(bot.x, bot.y, bot.z);
        if let Some(id) = spawn_one(world, bot, pos) {
            presence.entities.insert(bot.id.0, id);
        }
    }
}

fn spawn_one(world: &Arc<World>, bot: &Combatant, pos: Vector3<f64>) -> Option<i32> {
    if let Some(old) = world.get_entity_by_uuid(bot.id.0) {
        old.get_entity().remove();
    }
    let living = puppet(world, bot, pos);
    let id = living.entity.entity_id;
    let base: Arc<dyn EntityBase> = Arc::new(living);
    let _ = world.spawn_entity(base);
    if world.get_entity_by_id(id).is_some() {
        return Some(id);
    }
    if let Some(old) = world.get_entity_by_uuid(bot.id.0) {
        old.get_entity().remove();
    }
    let living = puppet(world, bot, pos);
    let id = living.entity.entity_id;
    let base: Arc<dyn EntityBase> = Arc::new(living);
    let _ = world.spawn_entity(base);
    world.get_entity_by_id(id).map(|_| id)
}

fn puppet(world: &Arc<World>, bot: &Combatant, pos: Vector3<f64>) -> LivingEntity {
    let entity = Entity::from_uuid(bot.id.0, world.clone(), pos, &EntityType::PLAYER);
    entity
        .set_custom_name(TextComponent::text(bot.name.clone()).color_named(bot.team.chat_color()));
    entity.set_custom_name_visible(true);
    lock_puppet(&entity);
    LivingEntity::new(entity)
}

pub fn sync_bots(world: &World, m: &BwMatch, presence: &mut BotPresence) {
    for bot in m.players.iter().filter(|p| p.bot) {
        let Some(&id) = presence.entities.get(&bot.id.0) else {
            continue;
        };
        let Some(entity) = world.get_entity_by_id(id) else {
            continue;
        };
        let base = entity.get_entity();
        lock_puppet(base);
        let pos = if bot.is_alive() {
            Vector3::new(bot.x, bot.y, bot.z)
        } else {
            Vector3::new(bot.x, bot.y - 20.0, bot.z)
        };
        base.teleport(pos, Some(bot.yaw), Some(bot.pitch), world);
        let head = ((bot.yaw * 256.0 / 360.0).rem_euclid(256.0)) as u8;
        world.broadcast_packet_all(&CHeadRot::new(VarInt(id), head));
        base.set_pose(if bot.sneaking && bot.is_alive() {
            EntityPose::Crouching
        } else {
            EntityPose::Standing
        });
        if bot.swinging && bot.is_alive() {
            world.broadcast_packet_all(&CSwingArm::new(VarInt(id), false));
        }
    }
}

fn lock_puppet(entity: &Entity) {
    entity.no_physics.store(true, Ordering::Relaxed);
    entity.has_no_gravity.store(true, Ordering::Relaxed);
    entity.velocity.store(Vector3::new(0.0, 0.0, 0.0));
}

pub fn despawn_bots(world: &World, presence: &mut BotPresence) {
    let mut ids: Vec<i32> = presence.entities.values().copied().collect();
    let mut uuids: Vec<Uuid> = presence.entities.keys().copied().collect();
    collect_orphan_player_puppets(world, &mut ids, &mut uuids);
    ids.sort_unstable();
    ids.dedup();
    uuids.sort_unstable();
    uuids.dedup();
    if !ids.is_empty() {
        world.broadcast_packet_all(&CRemoveEntities::new(
            &ids.iter().map(|&id| VarInt(id)).collect::<Vec<_>>(),
        ));
        for id in ids {
            if let Some(entity) = world.get_entity_by_id(id) {
                entity.get_entity().remove();
            }
        }
    }
    for uuid in &uuids {
        if let Some(entity) = world.get_entity_by_uuid(*uuid) {
            entity.get_entity().remove();
        }
    }
    if !uuids.is_empty() {
        world.broadcast_packet_all(&CRemovePlayerInfo::new(&uuids));
    }
    presence.entities.clear();
}

/// PLAYER living entities that are not a connected Java client. Leftover match puppets.
fn collect_orphan_player_puppets(world: &World, ids: &mut Vec<i32>, uuids: &mut Vec<Uuid>) {
    let humans: Vec<Uuid> = world
        .players
        .load()
        .iter()
        .map(|p| p.gameprofile.id)
        .collect();
    for entity in world.entities.load().iter() {
        let base = entity.get_entity();
        if base.entity_type != &EntityType::PLAYER {
            continue;
        }
        if humans.contains(&base.entity_uuid) {
            continue;
        }
        ids.push(base.entity_id);
        uuids.push(base.entity_uuid);
    }
}

fn announce_tab(world: &World, bot: &Combatant) {
    let name = bot.name.as_str();
    let display = TextComponent::text(bot.name.clone()).color_named(match bot.team {
        crate::team::TeamColor::Red => NamedColor::Red,
        crate::team::TeamColor::Blue => NamedColor::Blue,
        crate::team::TeamColor::Green => NamedColor::Green,
        crate::team::TeamColor::Yellow => NamedColor::Yellow,
    });
    world.broadcast_packet_all(&CPlayerInfoUpdate::new(
        (PlayerInfoFlags::ADD_PLAYER
            | PlayerInfoFlags::UPDATE_GAME_MODE
            | PlayerInfoFlags::UPDATE_LISTED
            | PlayerInfoFlags::UPDATE_LATENCY
            | PlayerInfoFlags::UPDATE_DISPLAY_NAME
            | PlayerInfoFlags::UPDATE_LIST_PRIORITY
            | PlayerInfoFlags::UPDATE_HAT)
            .bits(),
        &[Player {
            uuid: bot.id.0,
            actions: &[
                PlayerAction::AddPlayer {
                    name,
                    properties: &[],
                },
                PlayerAction::UpdateGameMode(VarInt(GameMode::Survival as i32)),
                PlayerAction::UpdateListed(true),
                PlayerAction::UpdateLatency(VarInt(0)),
                PlayerAction::UpdateListOrder(VarInt(0)),
                PlayerAction::UpdateHat(true),
                PlayerAction::UpdateDisplayName(Some(&display)),
            ],
        }],
    ));
}
