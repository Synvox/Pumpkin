//! Live-server match director.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::{Mutex, MutexGuard, OnceLock};

use pumpkin_core::entity::player::Player;
use pumpkin_core::world::World;
use pumpkin_data::attributes::Attributes;
use pumpkin_data::{Block, BlockStateId};
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_world::world::BlockFlags;
use uuid::Uuid;

use crate::arena::BreakResult;
use crate::catalog::{BwBlock, ShopItem};
use crate::combat::ATTACK_SPEED_18;
use crate::config::{BedwarsConfig, BotDifficulty, BotFillMode};
use crate::game::{BwMatch, MatchPhase, UpgradeKind};
use crate::gui::OpenGui;
use crate::map::{self, MapConfig};
use crate::player::{BotRole, Combatant, PlayerId};
use crate::presence::{self, BotPresence};
use crate::team::TeamColor;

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
    pub holograms: Vec<i32>,
}

impl Runtime {
    fn new() -> Self {
        Self {
            config: BedwarsConfig::default(),
            r#match: None,
            world: None,
            bots: BotPresence::default(),
            guis: HashMap::new(),
            holograms: Vec::new(),
        }
    }

    pub fn configure(&mut self, config: BedwarsConfig) {
        self.config = config;
        self.ensure_match();
    }

    pub fn attach_world(&mut self, world: &Arc<World>) {
        self.world = Some(world.clone());
        self.ensure_match();
        if let Some(m) = &self.r#match {
            apply_arena(world, &m.arena);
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
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        m.start();
        if let Some(world) = &self.world {
            presence::spawn_bots(world, m, &mut self.bots);
            crate::npc::spawn_shopkeepers(world, &m.map);
            self.holograms = crate::hologram::spawn_generators(world, m);
        }
        format!("Started {} ({} players)", m.map.name, m.players.len())
    }

    pub fn stop(&mut self) -> String {
        if let Some(m) = self.r#match.as_mut() {
            m.stop();
            m.reset_arena();
            if let Some(world) = &self.world {
                presence::despawn_bots(world, &mut self.bots);
                apply_arena(world, &m.arena);
            }
            return "Stopped".to_string();
        }
        "No match".to_string()
    }

    pub fn status(&self) -> String {
        self.r#match
            .as_ref()
            .map(|m| m.status_lines().join(" | "))
            .unwrap_or_else(|| "Bedwars idle".to_string())
    }

    pub fn set_map(&mut self, name: &str) -> String {
        self.config.map = name.to_string();
        let maps = self.config.maps_path();
        let (map, arena) = map::resolve_map(name, &maps);
        let map_name = map.name.clone();
        let mut next = BwMatch::new(map, arena, self.config.clone());
        if let Some(old) = self.r#match.take() {
            next.players = old.players;
        }
        if let Some(world) = &self.world {
            apply_arena(world, &next.arena);
        }
        self.r#match = Some(next);
        format!("Map set to {map_name}")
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
                BotRole::Rusher,
                self.config.bot_difficulty,
                spawn.xyz(),
            ));
            if let Some(p) = m.players.last_mut() {
                p.id = id;
            }
        }
        format!("Joined {}", team.name())
    }

    pub fn on_join(&mut self, player: &Player) {
        self.ensure_match();
        apply_18_pvp(player);
        let uuid = player.gameprofile.id;
        let name = player.gameprofile.name.clone();
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        if m.player_by_id(PlayerId(uuid)).is_none() {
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
                BotRole::Rusher,
                self.config.bot_difficulty,
                spawn.xyz(),
            );
            c.id = PlayerId(uuid);
            m.add_player(c);
        }
        if let Some(idx) = m.player_by_id(PlayerId(uuid)) {
            let spawn = m.map.team(m.players[idx].team).spawn;
            player
                .living_entity
                .entity
                .set_pos(Vector3::new(spawn.x, spawn.y, spawn.z));
        }
        crate::hologram::send_scoreboard(player, m);
    }

    pub fn on_leave(&mut self, uuid: Uuid) {
        self.guis.remove(&uuid);
        if let Some(m) = self.r#match.as_mut()
            && let Some(idx) = m.player_by_id(PlayerId(uuid))
        {
            m.players.remove(idx);
        }
    }

    pub fn tick(&mut self) {
        let Some(m) = self.r#match.as_mut() else {
            return;
        };
        if !matches!(m.phase, MatchPhase::Playing | MatchPhase::SuddenDeath) {
            return;
        }
        if let Some(world) = &self.world {
            for p in world.players.load().iter() {
                if let Some(idx) = m.player_by_id(PlayerId(p.gameprofile.id)) {
                    let pos = p.living_entity.entity.pos.load();
                    m.players[idx].x = pos.x;
                    m.players[idx].y = pos.y;
                    m.players[idx].z = pos.z;
                }
            }
        }
        m.tick_once();
        if let Some(world) = &self.world {
            presence::sync_bots(world, m, &mut self.bots);
            crate::hologram::sync(world, m);
        }
    }

    pub fn try_player_break(&mut self, uuid: Uuid, pos: BlockPos) -> Option<BreakResult> {
        let m = self.r#match.as_mut()?;
        let idx = m.player_by_id(PlayerId(uuid))?;
        Some(m.break_bed(idx, block_pos3(pos)))
    }

    pub fn player_place(&mut self, uuid: Uuid, pos: BlockPos) -> bool {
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
            apply_arena(world, &m.arena);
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
            apply_arena(world, &m.arena);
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
            m.kill(idx, None, "combat");
        }
    }

    pub fn set_gui(&mut self, uuid: Uuid, gui: OpenGui) {
        self.guis.insert(uuid, gui);
    }

    #[must_use]
    pub fn open_gui(&self, uuid: Uuid) -> Option<OpenGui> {
        self.guis.get(&uuid).copied()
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

    pub fn upgrade_for(&mut self, uuid: Uuid, kind: UpgradeKind) -> String {
        let Some(m) = self.r#match.as_mut() else {
            return "No match".to_string();
        };
        let Some(idx) = m.player_by_id(PlayerId(uuid)) else {
            return "Not in match".to_string();
        };
        crate::upgrades::upgrade_message(m.buy_upgrade(idx, kind)).to_string()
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

fn apply_arena(world: &Arc<World>, arena: &crate::arena::Arena) {
    for (pos, block) in &arena.live {
        let state = match block {
            BwBlock::Map(id) => BlockStateId::new_or_air(*id),
            other => Block::from_name(other.modern_name())
                .map(|b| b.default_state.id)
                .unwrap_or(Block::AIR.default_state.id),
        };
        world.set_block_state(
            &BlockPos(Vector3::new(pos.0, pos.1, pos.2)),
            state,
            BlockFlags::NOTIFY_LISTENERS,
        );
    }
}

/// Lookup helper used by events.
pub fn match_player_index(m: &BwMatch, uuid: Uuid) -> Option<usize> {
    m.player_by_id(PlayerId(uuid))
}

#[must_use]
pub fn current_map() -> Option<MapConfig> {
    lock().r#match.as_ref().map(|m| m.map.clone())
}
