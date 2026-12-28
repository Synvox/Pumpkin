//! Generator countdown labels and the match sidebar.

use pumpkin_core::entity::decoration::armor_stand::ArmorStandEntity;
use pumpkin_core::entity::player::Player;
use pumpkin_core::entity::{Entity, EntityBase};
use pumpkin_core::world::World;
use pumpkin_core::world::scoreboard::ScoreboardObjective;
use pumpkin_data::entity::EntityType;
use pumpkin_data::scoreboard::ScoreboardDisplaySlot;
use pumpkin_protocol::java::client::play::RenderType;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;
use std::sync::Arc;

use crate::game::{BwMatch, scoreboard_rows};
use crate::generators::{DiamondTier, EmeraldTier, GenKind};

pub const SIDEBAR: &str = "bedwars";

pub fn send_scoreboard(player: &Player, m: &BwMatch) {
    let world = player.world();
    ensure_sidebar(&world);
    let rows = scoreboard_rows(m, None);
    let mut sb = world
        .scoreboard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (i, row) in rows.iter().enumerate() {
        sb.set_score_value(player, row.as_str(), SIDEBAR, 15 - i as i32);
    }
}

fn ensure_sidebar(world: &World) {
    let mut sb = world
        .scoreboard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if sb.get_objective(SIDEBAR).is_some() {
        return;
    }
    sb.add_objective(
        world,
        ScoreboardObjective::new(
            SIDEBAR,
            TextComponent::text("BED WARS").color_named(NamedColor::Gold),
            RenderType::Integer,
            None,
            "dummy",
        ),
    );
    sb.set_display_objective(world, ScoreboardDisplaySlot::Sidebar, Some(SIDEBAR));
}

pub fn spawn_generators(world: &Arc<World>, m: &BwMatch) -> Vec<i32> {
    let mut ids = Vec::new();
    for generator in &m.generators {
        if !matches!(generator.kind, GenKind::Diamond | GenKind::Emerald) {
            continue;
        }
        let pos = Vector3::new(generator.x, generator.y + 2.4, generator.z);
        let entity = Entity::new(world.clone(), pos, &EntityType::ARMOR_STAND);
        entity.set_custom_name(TextComponent::text(generator_label(generator.kind, m.tick)));
        entity.set_custom_name_visible(true);
        entity.set_silent(true);
        let stand = ArmorStandEntity::new(entity);
        let base: Arc<dyn EntityBase> = Arc::new(stand);
        let id = base.get_entity().entity_id;
        if world.spawn_entity(base) {
            ids.push(id);
        }
    }
    ids
}

pub fn sync(world: &World, m: &BwMatch) {
    for player in world.players.load().iter() {
        send_scoreboard(player, m);
    }
}

pub fn generator_label(kind: GenKind, tick: u64) -> String {
    match kind {
        GenKind::Diamond => format!(
            "Diamond {} \u{00b7} {}",
            DiamondTier::from_tick(tick).label(),
            countdown(DiamondTier::from_tick(tick).interval(), tick)
        ),
        GenKind::Emerald => format!(
            "Emerald {} \u{00b7} {}",
            EmeraldTier::from_tick(tick).label(),
            countdown(EmeraldTier::from_tick(tick).interval(), tick)
        ),
        GenKind::Forge(_) => "Forge".to_string(),
    }
}

fn countdown(interval: u32, tick: u64) -> String {
    let left = interval.saturating_sub((tick % u64::from(interval)) as u32) / 20;
    format!("{left}s")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_include_tier() {
        let l = generator_label(GenKind::Diamond, 0);
        assert!(l.contains("I"));
        let l = generator_label(
            GenKind::Diamond,
            crate::timeline::GameEvent::DiamondIii.tick(),
        );
        assert!(l.contains("III"));
    }
}
