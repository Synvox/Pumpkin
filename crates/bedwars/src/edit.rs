//! In-world map annotation: fly around, place named signs, save `map.toml`.

use std::path::PathBuf;
use std::sync::Arc;

use pumpkin_core::entity::player::Player;
use pumpkin_core::world::World;
use pumpkin_data::data_component_impl::CustomNameImpl;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_protocol::codec::item_stack_seralizer::ItemStackSerializer;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::CSetPlayerInventory;
use pumpkin_util::GameMode;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;
use pumpkin_world::world::BlockFlags;

use crate::arena::BlockPos3;
use crate::map::{MapConfig, Vec3};
use crate::team::TeamColor;

pub const MARKER_LABELS: [&str; 7] = [
    "Item Shop",
    "Team Upgrades",
    "Forge",
    "Team Spawn",
    "Diamond Gen",
    "Emerald Gen",
    "Waiting Lobby",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerKind {
    Shop,
    Upgrades,
    Forge,
    Spawn,
    Diamond,
    Emerald,
    Lobby,
}

impl MarkerKind {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Shop => "Item Shop",
            Self::Upgrades => "Team Upgrades",
            Self::Forge => "Forge",
            Self::Spawn => "Team Spawn",
            Self::Diamond => "Diamond Gen",
            Self::Emerald => "Emerald Gen",
            Self::Lobby => "Waiting Lobby",
        }
    }
}

#[derive(Debug, Clone)]
pub struct PlacedMarker {
    pub pos: BlockPos3,
    pub kind: MarkerKind,
    pub team: Option<TeamColor>,
    pub yaw: f32,
}

#[derive(Debug, Clone)]
pub struct EditSession {
    pub original: MapConfig,
    pub working: MapConfig,
    pub markers: Vec<PlacedMarker>,
}

impl EditSession {
    #[must_use]
    pub fn new(map: MapConfig) -> Self {
        Self {
            original: map.clone(),
            working: map,
            markers: Vec::new(),
        }
    }
}

/// Parse hotbar names or typed sign text (`red shop`, `diamond`, `lobby`, …).
#[must_use]
pub fn parse_marker_text(text: &str) -> Option<(MarkerKind, Option<TeamColor>)> {
    let raw = text.trim().to_ascii_lowercase();
    if raw.is_empty() {
        return None;
    }
    let normalized = raw.replace(['_', '-'], " ");
    let team = TeamColor::ALL.iter().copied().find(|color| {
        let name = color.name().to_ascii_lowercase();
        let letter = color.letter().to_ascii_lowercase();
        normalized.split_whitespace().any(|word| word == name)
            || normalized
                .split_whitespace()
                .any(|word| word.len() == 1 && word.as_bytes()[0] == letter as u8)
    });
    let kind = if normalized.contains("upgrade") {
        MarkerKind::Upgrades
    } else if normalized.contains("shop") {
        MarkerKind::Shop
    } else if normalized.contains("forge") {
        MarkerKind::Forge
    } else if normalized.contains("spawn") {
        MarkerKind::Spawn
    } else if normalized.contains("diamond") {
        MarkerKind::Diamond
    } else if normalized.contains("emerald") {
        MarkerKind::Emerald
    } else if normalized.contains("lobby") {
        MarkerKind::Lobby
    } else {
        return None;
    };
    Some((kind, team))
}

#[must_use]
pub fn nearest_team(map: &MapConfig, pos: BlockPos3) -> TeamColor {
    let px = f64::from(pos.0);
    let py = f64::from(pos.1);
    let pz = f64::from(pos.2);
    TeamColor::ALL
        .into_iter()
        .min_by(|a, b| {
            let da = map.team(*a).bed.distance_sq(px, py, pz);
            let db = map.team(*b).bed.distance_sq(px, py, pz);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(TeamColor::Red)
}

/// Standing position from a placed sign block.
#[must_use]
pub fn standing_at(pos: BlockPos3) -> Vec3 {
    Vec3::new(
        f64::from(pos.0) + 0.5,
        f64::from(pos.1),
        f64::from(pos.2) + 0.5,
    )
}

pub fn apply_marker(map: &mut MapConfig, marker: &PlacedMarker) {
    let at = standing_at(marker.pos);
    match marker.kind {
        MarkerKind::Lobby => map.lobby = at,
        MarkerKind::Diamond => upsert_gen(&mut map.diamonds, at),
        MarkerKind::Emerald => upsert_gen(&mut map.emeralds, at),
        MarkerKind::Shop | MarkerKind::Upgrades | MarkerKind::Forge | MarkerKind::Spawn => {
            let team = marker.team.unwrap_or_else(|| nearest_team(map, marker.pos));
            let spot = map.team_mut(team);
            match marker.kind {
                MarkerKind::Shop => {
                    spot.shop = at;
                    spot.shop_yaw = Some(marker.yaw);
                }
                MarkerKind::Upgrades => {
                    spot.upgrades = at;
                    spot.upgrades_yaw = Some(marker.yaw);
                }
                MarkerKind::Forge => spot.forge = at,
                MarkerKind::Spawn => spot.spawn = at,
                _ => {}
            }
        }
    }
}

fn upsert_gen(list: &mut Vec<Vec3>, at: Vec3) {
    const REPLACE_RANGE: f64 = 12.0;
    if let Some(existing) = list
        .iter_mut()
        .min_by(|a, b| {
            a.distance_sq(at.x, at.y, at.z)
                .partial_cmp(&b.distance_sq(at.x, at.y, at.z))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .filter(|g| g.distance_sq(at.x, at.y, at.z) <= REPLACE_RANGE * REPLACE_RANGE)
    {
        *existing = at;
        return;
    }
    list.push(at);
}

pub fn record_marker(
    session: &mut EditSession,
    pos: BlockPos3,
    kind: MarkerKind,
    team: Option<TeamColor>,
    yaw: f32,
) -> String {
    session.markers.retain(|m| m.pos != pos);
    let team = match kind {
        MarkerKind::Shop | MarkerKind::Upgrades | MarkerKind::Forge | MarkerKind::Spawn => {
            Some(team.unwrap_or_else(|| nearest_team(&session.working, pos)))
        }
        _ => None,
    };
    let marker = PlacedMarker {
        pos,
        kind,
        team,
        yaw,
    };
    apply_marker(&mut session.working, &marker);
    let msg = confirm_line(&marker);
    session.markers.push(marker);
    msg
}

pub fn remove_marker(session: &mut EditSession, pos: BlockPos3) -> Option<String> {
    let idx = session.markers.iter().position(|m| m.pos == pos)?;
    let removed = session.markers.remove(idx);
    session.working = session.original.clone();
    for marker in &session.markers {
        apply_marker(&mut session.working, marker);
    }
    Some(format!("Removed {} marker", removed.kind.label()))
}

#[must_use]
pub fn confirm_line(marker: &PlacedMarker) -> String {
    let at = format!("({}, {}, {})", marker.pos.0, marker.pos.1, marker.pos.2);
    match (marker.kind, marker.team) {
        (kind, Some(team)) => format!("Marked {} {} at {at}", team.name(), kind.label()),
        (kind, None) => format!("Marked {} at {at}", kind.label()),
    }
}

pub fn give_marker_hotbar(player: &Arc<Player>) {
    for (slot, label) in MARKER_LABELS.iter().enumerate() {
        let mut stack = ItemStack::new(16, &Item::OAK_SIGN);
        stack.set_data_component(CustomNameImpl {
            name: TextComponent::text((*label).to_string()).color_named(NamedColor::Gold),
        });
        player.inventory.set_slot(slot, stack.clone());
        player.try_send_slot_set_packet(&CSetPlayerInventory::new(
            VarInt(slot as i32),
            &ItemStackSerializer::from(stack),
        ));
    }
    for slot in MARKER_LABELS.len()..9 {
        player.inventory.set_slot(slot, ItemStack::EMPTY.clone());
        player.try_send_slot_set_packet(&CSetPlayerInventory::new(
            VarInt(slot as i32),
            &ItemStackSerializer::from(ItemStack::EMPTY.clone()),
        ));
    }
}

pub fn clear_hotbar(player: &Arc<Player>) {
    for slot in 0..9 {
        player.inventory.set_slot(slot, ItemStack::EMPTY.clone());
        player.try_send_slot_set_packet(&CSetPlayerInventory::new(
            VarInt(slot as i32),
            &ItemStackSerializer::from(ItemStack::EMPTY.clone()),
        ));
    }
}

pub fn enter_creative_flight(player: &Arc<Player>) {
    player.set_gamemode(GameMode::Creative);
    player.set_allow_flight(true);
    player.set_flying(true);
}

pub fn leave_creative(player: &Arc<Player>) {
    player.set_flying(false);
    player.set_allow_flight(false);
    player.set_gamemode(GameMode::Survival);
}

#[must_use]
pub fn held_marker_label(player: &Player) -> Option<String> {
    let stack = player.inventory.held_item();
    if stack.is_empty() || stack.item.id != Item::OAK_SIGN.id {
        return None;
    }
    Some(stack.get_hover_name())
}

pub fn remove_sign_block(world: &Arc<World>, pos: BlockPos3) {
    world.set_block_state(
        &BlockPos(Vector3::new(pos.0, pos.1, pos.2)),
        pumpkin_data::Block::AIR.default_state.id,
        BlockFlags::NOTIFY_LISTENERS,
    );
}

#[must_use]
pub fn is_sign_block(block: &pumpkin_data::Block) -> bool {
    let name = block.name;
    name.contains("sign") && !name.contains("hanging")
}

pub fn save_map_toml(map: &MapConfig, maps_dir: &std::path::Path) -> Result<PathBuf, String> {
    let mut map = map.clone();
    map.annotated = true;
    let dir = maps_dir.join(map.name.to_ascii_lowercase());
    std::fs::create_dir_all(&dir).map_err(|err| err.to_string())?;
    let path = dir.join("map.toml");
    let text = toml::to_string_pretty(&map).map_err(|err| err.to_string())?;
    std::fs::write(&path, text).map_err(|err| err.to_string())?;
    Ok(path)
}

#[must_use]
pub fn save_summary(session: &EditSession) -> String {
    if session.markers.is_empty() {
        return "Saved map (no new markers)".to_string();
    }
    let mut lines = vec![format!("Saved {} markers:", session.markers.len())];
    for marker in &session.markers {
        lines.push(confirm_line(marker));
    }
    lines.join(" | ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::map::MapConfig;

    #[test]
    fn parse_hotbar_and_typed_overrides() {
        assert_eq!(
            parse_marker_text("Item Shop"),
            Some((MarkerKind::Shop, None))
        );
        assert_eq!(
            parse_marker_text("red shop"),
            Some((MarkerKind::Shop, Some(TeamColor::Red)))
        );
        assert_eq!(
            parse_marker_text("blue upgrades"),
            Some((MarkerKind::Upgrades, Some(TeamColor::Blue)))
        );
        assert_eq!(
            parse_marker_text("green forge"),
            Some((MarkerKind::Forge, Some(TeamColor::Green)))
        );
        assert_eq!(
            parse_marker_text("yellow spawn"),
            Some((MarkerKind::Spawn, Some(TeamColor::Yellow)))
        );
        assert_eq!(
            parse_marker_text("diamond"),
            Some((MarkerKind::Diamond, None))
        );
        assert_eq!(
            parse_marker_text("emerald"),
            Some((MarkerKind::Emerald, None))
        );
        assert_eq!(parse_marker_text("lobby"), Some((MarkerKind::Lobby, None)));
        assert_eq!(
            parse_marker_text("Waiting Lobby"),
            Some((MarkerKind::Lobby, None))
        );
        assert!(parse_marker_text("hello world").is_none());
    }

    #[test]
    fn nearest_team_picks_closest_bed() {
        let map = MapConfig::builtin();
        let red_bed = map.red.bed.block();
        assert_eq!(nearest_team(&map, red_bed), TeamColor::Red);
        let blue_bed = map.blue.bed.block();
        assert_eq!(nearest_team(&map, blue_bed), TeamColor::Blue);
    }

    #[test]
    fn save_round_trips_annotated_coords() {
        let map = MapConfig::bundled("eastwood").expect("eastwood");
        let mut session = EditSession::new(map);
        let shop_pos = (10, 73, 80);
        record_marker(
            &mut session,
            shop_pos,
            MarkerKind::Shop,
            Some(TeamColor::Red),
            90.0,
        );
        record_marker(
            &mut session,
            (0, 77, 77),
            MarkerKind::Forge,
            Some(TeamColor::Red),
            0.0,
        );
        record_marker(&mut session, (4, 72, 4), MarkerKind::Diamond, None, 0.0);
        record_marker(&mut session, (0, 118, 0), MarkerKind::Lobby, None, 0.0);
        let dir = tempfile::tempdir().expect("temp");
        let path = save_map_toml(&session.working, dir.path()).expect("write");
        let loaded = MapConfig::load_path(&path).expect("reload");
        assert!((loaded.red.shop.x - 10.5).abs() < 0.01);
        assert!((loaded.red.shop.y - 73.0).abs() < 0.01);
        assert!((loaded.red.shop.z - 80.5).abs() < 0.01);
        assert_eq!(loaded.red.shop_yaw, Some(90.0));
        assert!((loaded.red.forge.x - 0.5).abs() < 0.01);
        assert!((loaded.red.forge.z - 77.5).abs() < 0.01);
        assert!((loaded.lobby.y - 118.0).abs() < 0.01);
        assert!(
            loaded
                .diamonds
                .iter()
                .any(|d| (d.x - 4.5).abs() < 0.01 && (d.z - 4.5).abs() < 0.01)
        );
        assert_eq!(loaded.red.bed.y, session.original.red.bed.y);
        assert_eq!(loaded.build_max.y, session.original.build_max.y);
        assert!(loaded.annotated, "/bw save must set annotated = true");
    }
}
