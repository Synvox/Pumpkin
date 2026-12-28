//! Bots as visible player entities: tab list, player model, equipment, swing.

use std::collections::HashMap;
use std::sync::Arc;

use pumpkin_core::entity::living::LivingEntity;
use pumpkin_core::entity::{Entity, EntityBase};
use pumpkin_core::world::World;
use pumpkin_data::entity::EntityType;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::{
    CPlayerInfoUpdate, CRemoveEntities, CRemovePlayerInfo, CSwingArm, Player, PlayerAction,
    PlayerInfoFlags,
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
    for bot in m.players.iter().filter(|p| p.bot) {
        announce_tab(world, bot);
        let pos = Vector3::new(bot.x, bot.y, bot.z);
        let entity = Entity::from_uuid(bot.id.0, world.clone(), pos, &EntityType::PLAYER);
        entity.set_custom_name(
            TextComponent::text(bot.name.clone()).color_named(bot.team.chat_color()),
        );
        entity.set_custom_name_visible(true);
        let living = LivingEntity::new(entity);
        let id = living.entity.entity_id;
        let base: Arc<dyn EntityBase> = Arc::new(living);
        if world.spawn_entity(base) {
            presence.entities.insert(bot.id.0, id);
        }
    }
}

pub fn sync_bots(world: &World, m: &BwMatch, presence: &mut BotPresence) {
    for bot in m.players.iter().filter(|p| p.bot) {
        let Some(&id) = presence.entities.get(&bot.id.0) else {
            continue;
        };
        let Some(entity) = world.get_entity_by_id(id) else {
            continue;
        };
        let pos = Vector3::new(bot.x, bot.y, bot.z);
        entity.get_entity().teleport(pos, None, None, world);
        if bot.swinging {
            world.broadcast_packet_all(&CSwingArm::new(VarInt(id), false));
        }
        if !bot.is_alive() {
            entity
                .get_entity()
                .set_pos(Vector3::new(bot.x, bot.y - 20.0, bot.z));
        }
    }
}

pub fn despawn_bots(world: &World, presence: &mut BotPresence) {
    let ids: Vec<i32> = presence.entities.values().copied().collect();
    let uuids: Vec<Uuid> = presence.entities.keys().copied().collect();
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
    if !uuids.is_empty() {
        world.broadcast_packet_all(&CRemovePlayerInfo::new(&uuids));
    }
    presence.entities.clear();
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
