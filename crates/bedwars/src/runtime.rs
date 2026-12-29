//! Live-server match director.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, OnceLock};

use pumpkin_core::entity::player::{Player, TitleMode};
use pumpkin_core::plugin::gui::PluginInventory;
use pumpkin_core::world::World;
use pumpkin_data::attributes::Attributes;
use pumpkin_util::GameMode;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;
use rustc_hash::FxHashMap;
use uuid::Uuid;

use crate::arena::{BlockPos3, BreakResult};
use crate::catalog::{BwBlock, ShopCategory, ShopItem};
use crate::combat::ATTACK_SPEED_18;
use crate::config::{BedwarsConfig, BotDifficulty, BotFillMode};
use crate::edit::{self, EditSession, MarkerKind};
use crate::game::{BwMatch, MatchPhase, UpgradeKind};
use crate::gui::{self, OpenGui};
use crate::live_world;
use crate::map::{self, MapConfig};
use crate::npc::{self, NpcAnchor};
use crate::player::{BotRole, Combatant, LifeState, MAX_HEALTH, PlayerId};
use crate::presence::{self, BotPresence};
use crate::shop::BuyResult;
use crate::team::TeamColor;
use crate::upgrades::UpgradeBuy;

static STATE: OnceLock<Mutex<Runtime>> = OnceLock::new();

pub fn lock() -> MutexGuard<'static, Runtime> {
    STATE
        .get_or_init(|| Mutex::new(Runtime::new()))
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

pub struct Runtime {
    pub config: BedwarsConfig,
    pub r#match: Option<BwMatch>,
    pub world: Option<Arc<World>>,
    pub bots: BotPresence,
    pub guis: HashMap<Uuid, OpenGui>,
    pub shop_invs: HashMap<Uuid, Arc<PluginInventory>>,
    pub npc_anchors: Vec<NpcAnchor>,
    pub holograms: Vec<i32>,
    pub edit: Option<EditSession>,
    /// Bumped when a `/bw` command finishes so tests can wait for the spawn-task.
    pub command_seq: u64,
    applied: FxHashMap<BlockPos3, BwBlock>,
}

impl Runtime {
    fn new() -> Self {
        Self {
            config: BedwarsConfig::default(),
            r#match: None,
            world: None,
            bots: BotPresence::default(),
            guis: HashMap::new(),
            shop_invs: HashMap::new(),
            npc_anchors: Vec::new(),
            holograms: Vec::new(),
            edit: None,
            command_seq: 0,
            applied: FxHashMap::default(),
        }
    }

    pub fn configure(&mut self, config: BedwarsConfig) {
        self.config = config;
        self.ensure_match();
    }

    pub fn attach_world(&mut self, world: &Arc<World>) {
        self.world = Some(world.clone());
        live_world::pin_daylight(world);
        live_world::install_void_generator(world);
        self.ensure_match();
        if let Some(m) = self.r#match.as_mut() {
            live_world::ensure_spawn_footing(&mut m.arena, &m.map);
            self.applied.clear();
            live_world::stamp_into_world(
                world,
                &m.arena
                    .live
                    .iter()
                    .map(|(p, b)| (*p, *b))
                    .collect::<Vec<_>>(),
            );
            live_world::request_playable_chunks(world, &m.map);
            self.applied.clone_from(&m.arena.live);
        }
    }

    fn ensure_match(&mut self) {
        if self.r#match.is_some() {
            return;
        }
        let maps = self.config.maps_path();
        let (map, arena) = map::resolve_map(&self.config.map, &maps);
        self.r#match = Some(BwMatch::new(map, arena, self.config.clone()));
    }

    pub fn start(&mut self) -> String {
        self.ensure_match();
        // `PlayerJoinEvent` is fired after the spawn teleport packet. A Java
        // client can send `/bw start` before that handler records the human.
        let world = self.world.clone();
        if let Some(world) = &world {
            for player in world.players.load().iter() {
                self.ensure_combatant(player);
            }
            self.clear_live_entities(world);
        }
        let Some(m) = self.r#match.as_mut() else {
            return self.finish_cmd("No match".to_string());
        };
        m.start();
        if let Some(world) = &world {
            live_world::clear_lobby_cage(&mut m.arena, &m.map);
            live_world::unstamp_lobby_cage(world, &m.map, &m.arena);
            live_world::stamp_into_world(
                world,
                &m.arena
                    .live
                    .iter()
                    .map(|(p, b)| (*p, *b))
                    .collect::<Vec<_>>(),
            );
            live_world::request_playable_chunks(world, &m.map);
            self.applied.clone_from(&m.arena.live);
            for player in world.players.load().iter() {
                let Some(idx) = m.player_by_id(PlayerId(player.gameprofile.id)) else {
                    continue;
                };
                let team = m.players[idx].team;
                let pos = live_world::exact_spawn(m.map.team(team).spawn);
                live_world::teleport_player(player, pos);
                live_world::equip_starter(player, team);
                set_island_respawn(player, pos);
                crate::hologram::send_scoreboard(player, m);
            }
            presence::spawn_bots(world, m, &mut self.bots);
            self.npc_anchors = npc::spawn_shopkeepers(world, &m.map);
            self.holograms = crate::hologram::spawn_generators(world, m);
            live_world::spawn_generator_drops(world, &m.map);
            live_world::reveal_entities_to_players(world);
        }
        self.command_seq = self.command_seq.wrapping_add(1);
        format!("Started {} ({} players)", m.map.name, m.players.len())
    }

    fn finish_cmd(&mut self, msg: String) -> String {
        self.command_seq = self.command_seq.wrapping_add(1);
        msg
    }

    pub fn stop(&mut self) -> String {
        if self.r#match.is_none() {
            return self.finish_cmd("No match".to_string());
        }
        let world = self.world.clone();
        if let Some(world) = &world {
            self.clear_live_entities(world);
        }
        let Some(m) = self.r#match.as_mut() else {
            return self.finish_cmd("No match".to_string());
        };
        m.stop();
        m.clear_bots();
        m.reset_arena();
        if let Some(world) = &world {
            live_world::ensure_spawn_footing(&mut m.arena, &m.map);
            live_world::stamp_into_world(
                world,
                &m.arena
                    .live
                    .iter()
                    .map(|(p, b)| (*p, *b))
                    .collect::<Vec<_>>(),
            );
            live_world::request_playable_chunks(world, &m.map);
            self.applied.clone_from(&m.arena.live);
            let lobby = live_world::safe_spawn(&m.arena, m.map.lobby);
            for player in world.players.load().iter() {
                live_world::teleport_player(player, lobby);
                set_island_respawn(player, lobby);
                if player.gamemode.load() == GameMode::Spectator {
                    player.set_gamemode(GameMode::Survival);
                }
            }
        }
        self.command_seq = self.command_seq.wrapping_add(1);
        "Stopped".to_string()
    }

    pub fn status(&self) -> String {
        self.r#match
            .as_ref()
            .map(|m| m.status_lines().join(" | "))
            .unwrap_or_else(|| "Bedwars idle".to_string())
    }

    pub fn begin_edit(&mut self) -> String {
        self.ensure_match();
        if self
            .r#match
            .as_ref()
            .is_some_and(|m| matches!(m.phase, MatchPhase::Playing | MatchPhase::SuddenDeath))
        {
            let _ = self.stop();
        }
        let Some(m) = self.r#match.as_mut() else {
            return "No map loaded".to_string();
        };
        if let Some(world) = &self.world {
            live_world::clear_lobby_cage(&mut m.arena, &m.map);
            live_world::unstamp_lobby_cage(world, &m.map, &m.arena);
            for player in world.players.load().iter() {
                edit::enter_creative_flight(player);
                edit::give_marker_hotbar(player);
                player.send_system_message(
                    &TextComponent::text(
                        "Edit mode: place named signs, then /bw save or /bw edit cancel",
                    )
                    .color_named(NamedColor::Gold),
                );
            }
        }
        self.edit = Some(EditSession::new(m.map.clone()));
        "Edit mode on. Fly, place marker signs, /bw save when done.".to_string()
    }

    pub fn save_edit(&mut self) -> String {
        let Some(mut session) = self.edit.take() else {
            return "Not in edit mode".to_string();
        };
        let maps = self.config.maps_path();
        session.working.annotated = true;
        match edit::save_map_toml(&session.working, &maps) {
            Ok(path) => {
                if let Some(m) = self.r#match.as_mut() {
                    m.map = session.working.clone();
                    m.generators = m.map.generators();
                }
                if let Some(world) = self.world.clone() {
                    for marker in &session.markers {
                        edit::remove_sign_block(&world, marker.pos);
                    }
                    self.leave_edit_world(&world);
                }
                format!("{} -> {}", edit::save_summary(&session), path.display())
            }
            Err(err) => {
                self.edit = Some(session);
                format!("Save failed: {err}")
            }
        }
    }

    pub fn cancel_edit(&mut self) -> String {
        let Some(session) = self.edit.take() else {
            return "Not in edit mode".to_string();
        };
        if let Some(world) = self.world.clone() {
            for marker in &session.markers {
                edit::remove_sign_block(&world, marker.pos);
            }
            self.leave_edit_world(&world);
        }
        "Edit cancelled".to_string()
    }

    fn leave_edit_world(&mut self, world: &Arc<World>) {
        if let Some(m) = self.r#match.as_mut() {
            live_world::ensure_spawn_footing(&mut m.arena, &m.map);
            live_world::stamp_into_world(
                world,
                &m.arena
                    .live
                    .iter()
                    .map(|(p, b)| (*p, *b))
                    .collect::<Vec<_>>(),
            );
            let lobby = live_world::safe_spawn(&m.arena, m.map.lobby);
            for player in world.players.load().iter() {
                self.clear_gui(player.gameprofile.id);
                edit::leave_creative(player);
                edit::clear_hotbar(player);
                live_world::teleport_player(player, lobby);
            }
        }
    }

    pub fn on_sign_placed(&mut self, player: &Player, pos: BlockPos) -> Option<String> {
        let session = self.edit.as_mut()?;
        let label = edit::held_marker_label(player)?;
        let (kind, team) = edit::parse_marker_text(&label)?;
        let yaw = player.living_entity.entity.yaw.load();
        let msg = edit::record_marker(session, block_pos3(pos), kind, team, yaw);
        player
            .send_system_message(&TextComponent::text(msg.clone()).color_named(NamedColor::Green));
        Some(msg)
    }

    pub fn on_sign_text(
        &mut self,
        player: &Player,
        pos: BlockPos,
        lines: &[String],
    ) -> Option<String> {
        let session = self.edit.as_mut()?;
        let text = lines.join(" ");
        let (kind, team) = edit::parse_marker_text(&text)?;
        let yaw = player.living_entity.entity.yaw.load();
        let msg = edit::record_marker(session, block_pos3(pos), kind, team, yaw);
        player
            .send_system_message(&TextComponent::text(msg.clone()).color_named(NamedColor::Green));
        Some(msg)
    }

    /// Test helper: record a marker as if a sign was placed.
    pub fn record_edit_marker(
        &mut self,
        pos: BlockPos3,
        kind: MarkerKind,
        team: Option<TeamColor>,
        yaw: f32,
    ) -> Option<String> {
        let session = self.edit.as_mut()?;
        Some(edit::record_marker(session, pos, kind, team, yaw))
    }

    pub fn set_map(&mut self, name: &str) -> String {
        self.config.map = name.to_string();
        let maps = self.config.maps_path();
        let (map, arena) = map::resolve_map(name, &maps);
        let map_name = map.name.clone();
        let mut extra_clear: Vec<BlockPos3> = self.applied.keys().copied().collect();
        if let Some(old) = self.r#match.as_ref() {
            extra_clear.extend(old.arena.live.keys().copied());
            extra_clear.extend(old.arena.original.keys().copied());
            extra_clear.extend(old.arena.player_placed.iter().copied());
        }
        let mut next = BwMatch::new(map, arena, self.config.clone());
        if let Some(old) = self.r#match.take() {
            next.players = old.players.into_iter().filter(|p| !p.bot).collect();
        }
        let world = self.world.clone();
        if let Some(world) = &world {
            self.clear_live_entities(world);
            live_world::install_void_generator(world);
            live_world::ensure_spawn_footing(&mut next.arena, &next.map);
            let blocks: Vec<_> = next.arena.live.iter().map(|(p, b)| (*p, *b)).collect();
            live_world::stamp_replacing_wiping_disk(world, &blocks, &extra_clear);
            live_world::request_playable_chunks(world, &next.map);
            self.applied.clone_from(&next.arena.live);
            let lobby = live_world::safe_spawn(&next.arena, next.map.lobby);
            for player in world.players.load().iter() {
                live_world::teleport_player(player, lobby);
                set_island_respawn(player, lobby);
            }
        } else {
            let blocks: Vec<_> = next.arena.live.iter().map(|(p, b)| (*p, *b)).collect();
            let _ = live_world::replace_stamp(&blocks, &extra_clear);
            self.applied.clone_from(&next.arena.live);
        }
        self.r#match = Some(next);
        self.finish_cmd(format!("Map set to {map_name}"))
    }

    fn clear_live_entities(&mut self, world: &World) {
        presence::despawn_bots(world, &mut self.bots);
        npc::despawn_shopkeepers(world, &mut self.npc_anchors);
        crate::hologram::despawn(world, &mut self.holograms);
        live_world::despawn_non_players(world);
    }

    pub fn set_bots(&mut self, fill: BotFillMode, count: u8, diff: BotDifficulty) -> String {
        self.config.bot_fill = fill;
        self.config.bot_count = count;
        self.config.bot_difficulty = diff;
        if let Some(m) = self.r#match.as_mut() {
            m.config.bot_fill = fill;
            m.config.bot_count = count;
            m.config.bot_difficulty = diff;
        }
        format!("Bots {fill:?} count={count} {diff:?}")
    }

    /// Replace process-wide match state. Live-protocol tests share this process with unit tests.
    #[cfg(test)]
    pub fn reset_for_test(&mut self) {
        *self = Self::new();
        live_world::clear_all_pending_teleports();
    }

    pub fn join_team(&mut self, uuid: Uuid, team: TeamColor, name: &str) -> String {
        self.ensure_match();
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        let id = PlayerId(uuid);
        if let Some(idx) = m.player_by_id(id) {
            m.players[idx].team = team;
        } else {
            let spawn = m.map.team(team).spawn;
            m.add_player(Combatant::new(
                name.to_string(),
                team,
                false,
                BotRole::Bridger,
                self.config.bot_difficulty,
                spawn.xyz(),
            ));
            if let Some(p) = m.players.last_mut() {
                p.id = id;
            }
        }
        format!("Joined {}", team.name())
    }

    /// Record a connected Java player on the match roster.
    ///
    /// Pumpkin sends teleport id 1, then later fires `PlayerJoinEvent`. Until
    /// that event runs, `m.players` has no human even though the client is
    /// already in Play. `/bw start` calls this for every `world.players` entry
    /// so a command that races the join event still gears and teleports them.
    fn ensure_combatant(&mut self, player: &Player) {
        self.ensure_match();
        apply_18_pvp(player);
        let uuid = player.gameprofile.id;
        let name = player.gameprofile.name.clone();
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        if m.player_by_id(PlayerId(uuid)).is_some() {
            return;
        }
        let team = TeamColor::ALL
            .iter()
            .copied()
            .min_by_key(|t| m.team_size(*t))
            .unwrap_or(TeamColor::Red);
        let spawn = m.map.team(team).spawn;
        let mut c = Combatant::new(
            name,
            team,
            false,
            BotRole::Bridger,
            self.config.bot_difficulty,
            spawn.xyz(),
        );
        c.id = PlayerId(uuid);
        m.add_player(c);
    }

    pub fn on_join(&mut self, player: &Player) {
        self.ensure_combatant(player);
        let uuid = player.gameprofile.id;
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        let idx = m.player_by_id(PlayerId(uuid));
        let team = idx.map(|i| m.players[i].team).unwrap_or(TeamColor::Red);
        let dest = match m.phase {
            MatchPhase::Playing | MatchPhase::SuddenDeath => {
                live_world::exact_spawn(m.map.team(team).spawn)
            }
            MatchPhase::Waiting | MatchPhase::Ended => {
                live_world::safe_spawn(&m.arena, m.map.lobby)
            }
        };
        live_world::teleport_player(player, dest);
        set_island_respawn(player, dest);
        if matches!(m.phase, MatchPhase::Playing | MatchPhase::SuddenDeath) {
            live_world::equip_starter(player, team);
        }
        crate::hologram::send_scoreboard(player, m);
    }

    pub fn on_leave(&mut self, uuid: Uuid) {
        live_world::clear_pending_teleport(uuid);
        self.guis.remove(&uuid);
        if let Some(m) = self.r#match.as_mut()
            && let Some(idx) = m.player_by_id(PlayerId(uuid))
        {
            m.players.remove(idx);
        }
    }

    pub fn tick(&mut self) {
        if let Some(world) = &self.world {
            live_world::pin_daylight(world);
            live_world::flush_pending_teleports(world);
            live_world::reveal_entities_to_players(world);
            npc::tick_lock(world, &self.npc_anchors);
            self.lock_hunger();
            if self.edit.is_some() {
                for player in world.players.load().iter() {
                    if player.gamemode.load() != GameMode::Creative {
                        edit::enter_creative_flight(player);
                    }
                }
            }
        }
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        if !matches!(m.phase, MatchPhase::Playing | MatchPhase::SuddenDeath) {
            return;
        }
        if let Some(world) = &self.world {
            for p in world.players.load().iter() {
                if let Some(idx) = m.player_by_id(PlayerId(p.gameprofile.id)) {
                    if !m.players[idx].is_alive() || m.players[idx].pending_live_spawn {
                        continue;
                    }
                    let pos = p.living_entity.entity.pos.load();
                    m.players[idx].x = pos.x;
                    m.players[idx].y = pos.y;
                    m.players[idx].z = pos.z;
                }
            }
        }
        m.tick_once();
        if let Some(world) = &self.world {
            apply_human_lives(world, m);
            apply_kill_loot(world, m);
            live_world::sync_live_blocks(world, &m.arena, &mut self.applied);
            presence::sync_bots(world, m, &mut self.bots);
            crate::hologram::sync(world, m);
        }
    }

    pub fn try_player_break(&mut self, uuid: Uuid, pos: BlockPos) -> Option<BreakResult> {
        if let Some(session) = self.edit.as_mut() {
            let cell = block_pos3(pos);
            if let Some(msg) = edit::remove_marker(session, cell)
                && let Some(world) = &self.world
            {
                for player in world.players.load().iter() {
                    if player.gameprofile.id == uuid {
                        player.send_system_message(
                            &TextComponent::text(msg.clone()).color_named(NamedColor::Yellow),
                        );
                    }
                }
            }
            return Some(BreakResult::Broken(BwBlock::Air));
        }
        let m = self.r#match.as_mut()?;
        let idx = m.player_by_id(PlayerId(uuid))?;
        Some(m.break_bed(idx, block_pos3(pos)))
    }

    pub fn player_place(&mut self, uuid: Uuid, pos: BlockPos) -> bool {
        if self.edit.is_some() {
            return true;
        }
        let Some(m) = self.r#match.as_mut() else {
            return true;
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return true;
        };
        let team = m.players[idx].team;
        m.place_block(idx, block_pos3(pos), BwBlock::Wool(team))
    }

    pub fn player_tnt(&mut self, uuid: Uuid, pos: BlockPos) {
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return;
        };
        m.place_tnt(idx, block_pos3(pos));
        if let Some(world) = &self.world {
            live_world::sync_live_blocks(world, &m.arena, &mut self.applied);
        }
    }

    pub fn player_fireball(&mut self, uuid: Uuid) {
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return;
        };
        let _ = m.launch_fireball(idx);
        if let Some(world) = &self.world {
            live_world::sync_live_blocks(world, &m.arena, &mut self.applied);
        }
    }

    pub fn same_team_entities(&self, a: i32, b: i32) -> bool {
        let Some(m) = self.r#match.as_ref() else {
            return false;
        };
        let team_a = self.team_of_entity(m, a);
        let team_b = self.team_of_entity(m, b);
        matches!((team_a, team_b), (Some(x), Some(y)) if x == y)
    }

    fn team_of_entity(&self, m: &BwMatch, entity_id: i32) -> Option<TeamColor> {
        if let Some(uuid) = self
            .bots
            .entities
            .iter()
            .find(|(_, id)| **id == entity_id)
            .map(|(u, _)| *u)
            && let Some(idx) = m.player_by_id(PlayerId(uuid))
        {
            return Some(m.players[idx].team);
        }
        if let Some(world) = &self.world {
            for p in world.players.load().iter() {
                if p.living_entity.entity.entity_id == entity_id
                    && let Some(idx) = m.player_by_id(PlayerId(p.gameprofile.id))
                {
                    return Some(m.players[idx].team);
                }
            }
        }
        None
    }

    pub fn note_combat_tag(&mut self, damager: i32, victim: i32) {
        let Some(atk_id) = self.entity_player_id(damager) else {
            return;
        };
        let Some(vic_id) = self.entity_player_id(victim) else {
            return;
        };
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        let Some(atk) = m.player_by_id(atk_id) else {
            return;
        };
        let Some(vic) = m.player_by_id(vic_id) else {
            return;
        };
        m.tag_hit(atk, vic);
    }

    fn entity_player_id(&self, entity_id: i32) -> Option<PlayerId> {
        if let Some(uuid) = self
            .bots
            .entities
            .iter()
            .find(|(_, id)| **id == entity_id)
            .map(|(u, _)| *u)
        {
            return Some(PlayerId(uuid));
        }
        if let Some(world) = &self.world {
            for p in world.players.load().iter() {
                if p.living_entity.entity.entity_id == entity_id {
                    return Some(PlayerId(p.gameprofile.id));
                }
            }
        }
        None
    }

    pub fn note_death(&mut self, entity_id: i32) {
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        let uuid = self
            .bots
            .entities
            .iter()
            .find(|(_, id)| **id == entity_id)
            .map(|(u, _)| *u);
        if let Some(uuid) = uuid
            && let Some(idx) = m.player_by_id(PlayerId(uuid))
        {
            let killer = m.combat_log_killer(idx);
            m.kill(idx, killer, "combat");
        }
    }

    #[must_use]
    pub fn cancel_void_damage(&self, entity_id: i32) -> bool {
        let Some(m) = self.r#match.as_ref() else {
            return false;
        };
        if !matches!(m.phase, MatchPhase::Playing | MatchPhase::SuddenDeath) {
            return false;
        }
        self.team_of_entity(m, entity_id).is_some()
    }

    pub fn handle_player_death(&mut self, player: &Player) -> bool {
        let Some(m) = self.r#match.as_mut() else {
            return false;
        };
        if !matches!(m.phase, MatchPhase::Playing | MatchPhase::SuddenDeath) {
            return false;
        }
        let Some(idx) = m.player_by_id(PlayerId(player.gameprofile.id)) else {
            return false;
        };
        if m.players[idx].is_alive() {
            let killer = m.combat_log_killer(idx);
            m.kill(idx, killer, "combat");
        }
        player.set_health(MAX_HEALTH);
        true
    }

    pub fn set_gui(&mut self, uuid: Uuid, gui: OpenGui) {
        self.guis.insert(uuid, gui);
    }

    pub fn clear_gui(&mut self, uuid: Uuid) {
        self.guis.remove(&uuid);
        self.shop_invs.remove(&uuid);
    }

    #[must_use]
    pub fn open_gui(&self, uuid: Uuid) -> Option<OpenGui> {
        self.guis.get(&uuid).copied()
    }

    fn gui_inventory(&mut self, uuid: Uuid) -> Arc<PluginInventory> {
        self.shop_invs
            .entry(uuid)
            .or_insert_with(|| Arc::new(PluginInventory::new(54)))
            .clone()
    }

    pub fn open_item_shop(&mut self, player: &Player) {
        let uuid = player.gameprofile.id;
        let team = self.player_team(uuid).unwrap_or(TeamColor::Red);
        let mut purse = crate::inventory::BwInventory::starter();
        gui::sync_currencies_from_live(player, &mut purse);
        if let Some(m) = self.r#match.as_ref()
            && let Some(idx) = m.player_by_id(PlayerId(uuid))
        {
            purse = m.players[idx].inv.clone();
            gui::sync_currencies_from_live(player, &mut purse);
        }
        let inv = self.gui_inventory(uuid);
        gui::open_shop(player, &inv, ShopCategory::QuickBuy, team, &purse);
        self.set_gui(uuid, OpenGui::Shop(ShopCategory::QuickBuy));
    }

    pub fn open_team_upgrades(&mut self, player: &Player) {
        let uuid = player.gameprofile.id;
        let (upgrades, mut purse) = self
            .r#match
            .as_ref()
            .and_then(|m| {
                let idx = m.player_by_id(PlayerId(uuid))?;
                Some((
                    m.teams[m.players[idx].team.id() as usize].upgrades.clone(),
                    m.players[idx].inv.clone(),
                ))
            })
            .unwrap_or_else(|| {
                (
                    crate::upgrades::TeamUpgrades::default(),
                    crate::inventory::BwInventory::starter(),
                )
            });
        gui::sync_currencies_from_live(player, &mut purse);
        let inv = self.gui_inventory(uuid);
        gui::open_upgrades(player, &inv, &upgrades, &purse);
        self.set_gui(uuid, OpenGui::Upgrades);
    }

    pub fn switch_shop_tab(&mut self, player: &Player, next: ShopCategory) {
        let uuid = player.gameprofile.id;
        let team = self.player_team(uuid).unwrap_or(TeamColor::Red);
        let mut purse = self.player_purse(uuid);
        gui::sync_currencies_from_live(player, &mut purse);
        if let Some(inv) = self.shop_invs.get(&uuid).cloned() {
            gui::refresh_shop(player, &inv, next, team, &purse);
        }
        self.set_gui(uuid, OpenGui::Shop(next));
    }

    pub fn buy_for(&mut self, uuid: Uuid, item: ShopItem) -> String {
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return "Not in match".to_string();
        };
        crate::shop::buy_message(m.buy(idx, item)).to_string()
    }

    pub fn buy_for_player(&mut self, player: &Player, item: ShopItem) -> String {
        let uuid = player.gameprofile.id;
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return "Not in match".to_string();
        };
        gui::sync_currencies_from_live(player, &mut m.players[idx].inv);
        let team = m.players[idx].team;
        let result = m.buy(idx, item);
        let msg = crate::shop::buy_message(result);
        match result {
            BuyResult::Bought => {
                gui::push_currencies_to_live(player, &m.players[idx].inv);
                gui::grant_purchased(player, item, team);
                gui::play_feedback(player, true);
                player.send_system_message(
                    &TextComponent::text("Purchased").color_named(NamedColor::Green),
                );
            }
            BuyResult::CannotAfford { .. } => {
                gui::play_feedback(player, false);
            }
            BuyResult::AlreadyOwned => {}
        }
        if let Some(inv) = self.shop_invs.get(&uuid).cloned()
            && let OpenGui::Shop(cat) = self
                .guis
                .get(&uuid)
                .copied()
                .unwrap_or(OpenGui::Shop(crate::catalog::ShopCategory::QuickBuy))
        {
            let purse = m.players[idx].inv.clone();
            gui::refresh_shop(player, &inv, cat, team, &purse);
        }
        msg.to_string()
    }

    pub fn upgrade_for(&mut self, uuid: Uuid, kind: UpgradeKind) -> String {
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return "Not in match".to_string();
        };
        crate::upgrades::upgrade_message(m.buy_upgrade(idx, kind)).to_string()
    }

    pub fn upgrade_for_player(&mut self, player: &Player, kind: UpgradeKind) -> String {
        let uuid = player.gameprofile.id;
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return "Not in match".to_string();
        };
        gui::sync_currencies_from_live(player, &mut m.players[idx].inv);
        let team = m.players[idx].team;
        let result = m.buy_upgrade(idx, kind);
        if result == UpgradeBuy::Bought {
            gui::push_currencies_to_live(player, &m.players[idx].inv);
            gui::play_feedback(player, true);
        } else {
            gui::play_feedback(player, false);
        }
        if let Some(inv) = self.shop_invs.get(&uuid).cloned() {
            let upgrades = m.teams[team.id() as usize].upgrades.clone();
            let purse = m.players[idx].inv.clone();
            gui::refresh_upgrades(player, &inv, &upgrades, &purse);
        }
        crate::upgrades::upgrade_message(result).to_string()
    }

    fn player_team(&self, uuid: Uuid) -> Option<TeamColor> {
        let m = self.r#match.as_ref()?;
        let idx = m.player_by_id(PlayerId(uuid))?;
        Some(m.players[idx].team)
    }

    fn player_purse(&self, uuid: Uuid) -> crate::inventory::BwInventory {
        self.r#match
            .as_ref()
            .and_then(|m| {
                m.player_by_id(PlayerId(uuid))
                    .map(|idx| m.players[idx].inv.clone())
            })
            .unwrap_or_else(crate::inventory::BwInventory::starter)
    }

    pub fn lock_hunger(&self) {
        let Some(world) = &self.world else {
            return;
        };
        for player in world.players.load().iter() {
            let hunger = &player.hunger_manager;
            let dirty = hunger.level.load() != 20
                || (hunger.saturation.load() - 20.0).abs() > 0.01
                || hunger.exhaustion.load() > 0.0;
            hunger.set_level(20);
            hunger.set_saturation(20.0);
            hunger.set_exhaustion(0.0);
            if dirty {
                player.send_health();
            }
        }
    }
}

fn apply_kill_loot(world: &World, m: &mut BwMatch) {
    for player in world.players.load().iter() {
        let Some(idx) = m.player_by_id(PlayerId(player.gameprofile.id)) else {
            continue;
        };
        let pile = m.players[idx].take_kill_loot();
        if pile.is_empty() {
            continue;
        }
        gui::grant_kill_loot(player, pile);
    }
}

fn set_island_respawn(player: &Player, pos: Vector3<f64>) {
    let _ = player.set_respawn_point(
        player.world().dimension.clone(),
        BlockPos::new(
            pos.x.floor() as i32,
            pos.y.floor() as i32,
            pos.z.floor() as i32,
        ),
        0.0,
        0.0,
        true,
    );
}

fn apply_human_lives(world: &World, m: &mut BwMatch) {
    let void_y = m.arena.void_y;
    let overview = Vector3::new(
        f64::midpoint(m.map.build_min.x, m.map.build_max.x),
        m.map.build_max.y + 8.0,
        f64::midpoint(m.map.build_min.z, m.map.build_max.z),
    );
    for player in world.players.load().iter() {
        let Some(idx) = m.player_by_id(PlayerId(player.gameprofile.id)) else {
            continue;
        };
        match m.players[idx].life {
            LifeState::Respawning { ticks } => {
                let secs = ticks.div_ceil(20).max(1);
                player.show_title(
                    &TextComponent::text(format!("{secs}")).color_named(NamedColor::Red),
                    &TitleMode::Title,
                );
                player.show_title(
                    &TextComponent::text("RESPAWNING").color_named(NamedColor::Yellow),
                    &TitleMode::SubTitle,
                );
            }
            LifeState::Alive => {
                let world_pos = player.living_entity.entity.pos.load();
                let spawn = Vector3::new(
                    m.players[idx].spawn_x,
                    m.players[idx].spawn_y,
                    m.players[idx].spawn_z,
                );
                if m.players[idx].pending_live_spawn || world_pos.y < f64::from(void_y + 8) {
                    live_world::teleport_player(player, spawn);
                    live_world::equip_starter(player, m.players[idx].team);
                    set_island_respawn(player, spawn);
                    player.set_health(MAX_HEALTH);
                    m.players[idx].pending_live_spawn = false;
                    if player.gamemode.load() != GameMode::Survival {
                        player.set_gamemode(GameMode::Survival);
                    }
                }
            }
            LifeState::Eliminated => {
                if player.gamemode.load() != GameMode::Spectator {
                    player.set_gamemode(GameMode::Spectator);
                    live_world::teleport_player(player, overview);
                }
            }
        }
    }
}

fn block_pos3(pos: BlockPos) -> (i32, i32, i32) {
    (pos.0.x, pos.0.y, pos.0.z)
}

fn apply_18_pvp(player: &Player) {
    player
        .living_entity
        .set_attribute_base(&Attributes::ATTACK_SPEED, ATTACK_SPEED_18);
}

/// Lookup helper used by events.
pub fn match_player_index(m: &BwMatch, uuid: Uuid) -> Option<usize> {
    m.player_by_id(PlayerId(uuid))
}

#[must_use]
pub fn current_map() -> Option<MapConfig> {
    lock().r#match.as_ref().map(|m| m.map.clone())
}
