//! Generator countdown labels and the match sidebar.

use pumpkin_core::entity::decoration::armor_stand::ArmorStandEntity;
use pumpkin_core::entity::player::Player;
use pumpkin_core::entity::{Entity, EntityBase};
use pumpkin_core::world::World;
use pumpkin_core::world::scoreboard::{ScoreboardObjective, ScoreboardScore};
use pumpkin_data::entity::EntityType;
use pumpkin_data::scoreboard::ScoreboardDisplaySlot;
use pumpkin_protocol::NumberFormat;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::RenderType;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;
use std::sync::Arc;

use crate::game::{BwMatch, sidebar_date};
use crate::generators::{DiamondTier, EmeraldTier, GenKind};
use crate::player::PlayerId;
use crate::team::TeamColor;
use crate::timeline;

pub const SIDEBAR: &str = "bedwars";

const LINE_IDS: [&str; 15] = [
    "bw00", "bw01", "bw02", "bw03", "bw04", "bw05", "bw06", "bw07", "bw08", "bw09", "bw10", "bw11",
    "bw12", "bw13", "bw14",
];

pub fn send_scoreboard(player: &Player, m: &BwMatch) {
    let world = player.world();
    ensure_sidebar(&world);
    let viewer = m.player_by_id(PlayerId(player.gameprofile.id));
    let lines = sidebar_components(m, viewer);
    let mut sb = world
        .scoreboard
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    for (i, (id, text)) in lines.iter().enumerate() {
        let score = 15 - i as i32;
        sb.update_score(
            player,
            ScoreboardScore::new(
                (*id).to_string(),
                SIDEBAR,
                VarInt(score),
                Some(text.clone()),
                Some(NumberFormat::Blank),
            ),
        );
    }
}

fn sidebar_components(m: &BwMatch, viewer: Option<usize>) -> Vec<(&'static str, TextComponent)> {
    let date = sidebar_date();
    let mut lines = Vec::new();
    lines.push((
        LINE_IDS[0],
        TextComponent::text(format!("{date} bw01")).color_named(NamedColor::Gray),
    ));
    lines.push((LINE_IDS[1], TextComponent::text(" ")));
    if let Some(next) = timeline::next_event(m.tick) {
        let time = {
            let s = next.ticks_left / 20;
            format!("{}:{:02}", s / 60, s % 60)
        };
        lines.push((
            LINE_IDS[2],
            TextComponent::text(format!("{} in ", next.event.sidebar_name()))
                .color_named(NamedColor::White)
                .add_child(TextComponent::text(time).color_named(NamedColor::Green)),
        ));
    } else {
        lines.push((LINE_IDS[2], TextComponent::text(" ")));
    }
    lines.push((LINE_IDS[3], TextComponent::text("  ")));
    let you = viewer.map(|i| m.players[i].team);
    for (n, team) in TeamColor::ALL.iter().copied().enumerate() {
        let alive = m.team_alive(team);
        let status = if m.teams[team.id() as usize].bed_alive {
            TextComponent::text("\u{2713}").color_named(NamedColor::Green)
        } else if alive > 0 {
            TextComponent::text(alive.to_string()).color_named(NamedColor::Green)
        } else {
            TextComponent::text("\u{2717}").color_named(NamedColor::Red)
        };
        let mut row = TextComponent::text(team.letter().to_string())
            .color_named(team.chat_color())
            .add_child(
                TextComponent::text(format!(" {}: ", team.name())).color_named(NamedColor::White),
            )
            .add_child(status);
        if you == Some(team) {
            row = row.add_child(TextComponent::text(" YOU").color_named(NamedColor::Gray));
        }
        lines.push((LINE_IDS[4 + n], row));
    }
    lines.push((LINE_IDS[8], TextComponent::text("   ")));
    let (kills, finals, beds) = viewer
        .and_then(|i| m.players.get(i))
        .map(|p| (p.kills, p.final_kills, p.beds))
        .unwrap_or((0, 0, 0));
    lines.push((LINE_IDS[9], stat_line("Kills: ", kills)));
    lines.push((LINE_IDS[10], stat_line("Final Kills: ", finals)));
    lines.push((LINE_IDS[11], stat_line("Beds Broken: ", beds)));
    lines.push((LINE_IDS[12], TextComponent::text("    ")));
    lines.push((
        LINE_IDS[13],
        TextComponent::text("pumpkin.bedwars").color_named(NamedColor::Yellow),
    ));
    lines
}

fn stat_line(label: &str, n: u32) -> TextComponent {
    TextComponent::text(label.to_string())
        .color_named(NamedColor::White)
        .add_child(TextComponent::text(n.to_string()).color_named(NamedColor::Green))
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
            TextComponent::text("BED WARS")
                .color_named(NamedColor::Yellow)
                .bold(),
            RenderType::Integer,
            Some(NumberFormat::Blank),
            "dummy",
        ),
    );
    sb.set_display_objective(world, ScoreboardDisplaySlot::Sidebar, Some(SIDEBAR));
}

pub fn despawn(world: &World, ids: &mut Vec<i32>) {
    if ids.is_empty() {
        return;
    }
    world.broadcast_packet_all(&pumpkin_protocol::java::client::play::CRemoveEntities::new(
        &ids.iter().map(|&id| VarInt(id)).collect::<Vec<_>>(),
    ));
    for id in ids.drain(..) {
        if let Some(entity) = world.get_entity_by_id(id) {
            entity.get_entity().remove();
        }
    }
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
    use crate::config::BedwarsConfig;
    use crate::game::BwMatch;
    use crate::map::builtin_map;
    use crate::team::TeamColor;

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

    #[test]
    fn sidebar_matches_hypixel_layout() {
        let (map, arena) = builtin_map("sb");
        let mut m = BwMatch::new(map, arena, BedwarsConfig::default());
        m.start();
        let i = m
            .players
            .iter()
            .position(|p| p.team == TeamColor::Red)
            .expect("red");
        m.players[i].bot = false;
        m.players[i].kills = 3;
        m.players[i].final_kills = 1;
        m.players[i].beds = 2;
        let rows = crate::game::scoreboard_rows_at(&m, Some(i), "12/28/26");
        assert_eq!(rows[0], "12/28/26 bw01");
        assert_eq!(rows[1], "");
        assert!(
            rows[2].starts_with("Diamond II in "),
            "one countdown line, got {:?}",
            rows[2]
        );
        assert!(
            !rows.iter().skip(3).any(|r| r.contains(" in ")),
            "only one event countdown: {rows:?}"
        );
        assert!(rows[4].starts_with("R Red: "));
        assert!(
            rows[4].contains("YOU"),
            "own team tagged YOU: {:?}",
            rows[4]
        );
        assert!(rows[5].starts_with("B Blue: "));
        assert!(rows[6].starts_with("G Green: "));
        assert!(rows[7].starts_with("Y Yellow: "));
        assert_eq!(rows[9], "Kills: 3");
        assert_eq!(rows[10], "Final Kills: 1");
        assert_eq!(rows[11], "Beds Broken: 2");
        assert_eq!(rows[rows.len() - 1], "pumpkin.bedwars");
        assert_eq!(rows.iter().filter(|r| r.contains("Diamond")).count(), 1);
    }
}
