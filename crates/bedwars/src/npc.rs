//! Item shop and team upgrades villagers at every base.

use std::sync::Arc;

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

pub fn spawn_shopkeepers(world: &Arc<World>, map: &MapConfig) {
    for color in TeamColor::ALL {
        let shop = map.team(color).shop;
        spawn_named(
            world,
            Vector3::new(shop.x, shop.y, shop.z),
            format!("Item Shop [{}]", color.name()),
            TAG_SHOP,
        );
        let up = map.team(color).upgrades;
        spawn_named(
            world,
            Vector3::new(up.x, up.y, up.z),
            format!("Team Upgrades [{}]", color.name()),
            TAG_UPGRADES,
        );
    }
}

fn spawn_named(world: &Arc<World>, pos: Vector3<f64>, name: String, tag: &str) {
    let entity = Entity::new(world.clone(), pos, &EntityType::VILLAGER);
    let base: Arc<dyn EntityBase> = VillagerEntity::new(entity) as Arc<dyn EntityBase>;
    base.get_entity().set_custom_name(TextComponent::text(name));
    base.get_entity().set_custom_name_visible(true);
    let _ = base.get_entity().add_scoreboard_tag(tag);
    let _ = world.spawn_entity(base);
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
