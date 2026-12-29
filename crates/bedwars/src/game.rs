//! 4v4v4v4 match: beds, generators, shops, win conditions.

use crate::ai;
use crate::arena::{Arena, BreakResult};
use crate::catalog::{BwBlock, Currency, ShopItem};
use crate::combat::{fireball_knockback, heal_tick, melee_hit};
use crate::config::{BedwarsConfig, BotFillMode};
use crate::generators::{
    DiamondTier, EmeraldTier, FORGE_SPLIT_RADIUS, ForgeClock, GenKind, Generator, SharedGenClock,
    split_or_ground,
};
use crate::inventory::ResourcePile;
use crate::map::MapConfig;
use crate::player::{
    BotRole, COMBAT_LOG_TICKS, Combatant, LifeState, PlayerId, SHOP_BUY_RANGE, SHOP_MIN_TICKS,
    UPGRADE_BUY_RANGE, UPGRADE_MIN_TICKS,
};
use crate::shop::{self, BuyResult};
use crate::team::TeamColor;
use crate::timeline::{self, GameEvent};
use crate::traps::{TrapKind, TrapTrigger};
use crate::upgrades::{TeamUpgrades, UpgradeBuy};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MatchPhase {
    Waiting,
    Playing,
    SuddenDeath,
    Ended,
}

#[derive(Debug, Clone)]
pub struct TeamRuntime {
    pub color: TeamColor,
    pub bed_alive: bool,
    pub upgrades: TeamUpgrades,
    pub forge: ForgeClock,
}

impl TeamRuntime {
    fn new(color: TeamColor) -> Self {
        Self {
            color,
            bed_alive: true,
            upgrades: TeamUpgrades::default(),
            forge: ForgeClock::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct BwMatch {
    pub map: MapConfig,
    pub arena: Arena,
    pub teams: [TeamRuntime; 4],
    pub players: Vec<Combatant>,
    pub generators: Vec<Generator>,
    pub diamond_clocks: Vec<SharedGenClock>,
    pub emerald_clocks: Vec<SharedGenClock>,
    pub phase: MatchPhase,
    pub tick: u64,
    pub winner: Option<TeamColor>,
    pub config: BedwarsConfig,
    pub broadcasts: Vec<String>,
    pub iron_spawned: u32,
    pub seed: u64,
    pub log: Vec<MatchLog>,
    pub plans: [crate::ai::TeamPlan; 4],
}

impl BwMatch {
    #[must_use]
    pub fn new(map: MapConfig, arena: Arena, config: BedwarsConfig) -> Self {
        let generators = map.generators();
        let diamond_clocks = generators
            .iter()
            .filter(|g| matches!(g.kind, GenKind::Diamond))
            .map(|_| SharedGenClock::default())
            .collect();
        let emerald_clocks = generators
            .iter()
            .filter(|g| matches!(g.kind, GenKind::Emerald))
            .map(|_| SharedGenClock::default())
            .collect();
        Self {
            map,
            arena,
            teams: TeamColor::ALL.map(TeamRuntime::new),
            players: Vec::new(),
            generators,
            diamond_clocks,
            emerald_clocks,
            phase: MatchPhase::Waiting,
            tick: 0,
            winner: None,
            config,
            broadcasts: Vec::new(),
            iron_spawned: 0,
            seed: 0,
            log: Vec::new(),
            plans: Default::default(),
        }
    }

    pub fn add_player(&mut self, player: Combatant) {
        self.players.push(player);
    }

    /// Drop leftover match puppets so `/bw start` always fills a fresh 15-bot roster.
    pub fn clear_bots(&mut self) {
        self.players.retain(|p| !p.bot);
    }

    pub fn fill_bots(&mut self) {
        match self.config.bot_fill {
            BotFillMode::Off => return,
            BotFillMode::Fill => {
                for team in TeamColor::ALL {
                    while self.team_size(team) < TeamColor::MAX_PLAYERS {
                        self.spawn_bot(team);
                    }
                }
            }
            BotFillMode::Count => {
                let want = self.config.bot_count as usize;
                let mut i = 0;
                while self.players.iter().filter(|p| p.bot).count() < want
                    && self.players.len() < 16
                {
                    self.spawn_bot(TeamColor::ALL[i % 4]);
                    i += 1;
                }
            }
        }
    }

    fn spawn_bot(&mut self, team: TeamColor) {
        let slot = self.team_size(team);
        let spawn = self.map.team(team).spawn;
        let name = format!("{}{}", team.name(), slot + 1);
        let mut bot = Combatant::new(
            name,
            team,
            true,
            BotRole::for_slot(slot.wrapping_add(self.seed as usize)),
            self.config.bot_difficulty,
            spawn.xyz(),
        );
        bot.id = PlayerId(uuid::Uuid::from_u128(
            bot.id.0.as_u128() ^ u128::from(self.seed),
        ));
        self.players.push(bot);
    }

    #[must_use]
    pub fn team_size(&self, team: TeamColor) -> usize {
        self.players.iter().filter(|p| p.team == team).count()
    }

    #[must_use]
    pub fn team_alive(&self, team: TeamColor) -> usize {
        self.players
            .iter()
            .filter(|p| p.team == team && !p.is_eliminated())
            .count()
    }

    pub fn start(&mut self) {
        if self.phase != MatchPhase::Waiting {
            return;
        }
        self.clear_bots();
        self.seed = self.seed.wrapping_add(1);
        crate::live_world::ensure_spawn_footing(&mut self.arena, &self.map);
        self.fill_bots();
        for p in &mut self.players {
            let spawn = self.map.team(p.team).spawn;
            p.set_pos(spawn.x, spawn.y, spawn.z);
            p.spawn_x = spawn.x;
            p.spawn_y = spawn.y;
            p.spawn_z = spawn.z;
            p.life = LifeState::Alive;
            p.health = crate::player::MAX_HEALTH;
            p.shop_ticks = 0;
            p.shop_cooldown = 0;
            p.upgrade_ticks = 0;
            p.visited_forge = false;
        }
        self.phase = MatchPhase::Playing;
        self.broadcasts
            .push(format!("Bedwars started on {}", self.map.name));
    }

    pub fn stop(&mut self) {
        self.phase = MatchPhase::Ended;
        self.broadcasts.push("Match stopped".to_string());
    }

    pub fn assign_team(&mut self, id: PlayerId, team: TeamColor) -> bool {
        if self.team_size(team) >= TeamColor::MAX_PLAYERS {
            return false;
        }
        if let Some(p) = self.players.iter_mut().find(|p| p.id == id) {
            p.team = team;
            let spawn = self.map.team(team).spawn;
            p.spawn_x = spawn.x;
            p.spawn_y = spawn.y;
            p.spawn_z = spawn.z;
            return true;
        }
        false
    }

    pub fn tick_once(&mut self) {
        if !matches!(self.phase, MatchPhase::Playing | MatchPhase::SuddenDeath) {
            return;
        }
        let prev = self.tick;
        self.tick += 1;
        self.handle_timeline(prev);
        self.tick_generators();
        self.tick_players();
        self.tick_traps();
        ai::tick_bots(self);
        self.check_win();
    }

    fn handle_timeline(&mut self, prev: u64) {
        for event in timeline::events_due(prev, self.tick) {
            self.broadcasts.push(format!("{}!", event.name()));
            self.log.push(MatchLog {
                tick: self.tick,
                kind: LogKind::Timeline(event),
            });
            match event {
                GameEvent::BedDestruction => {
                    for team in &mut self.teams {
                        team.bed_alive = false;
                    }
                    self.destroy_all_beds();
                }
                GameEvent::SuddenDeath => self.phase = MatchPhase::SuddenDeath,
                GameEvent::GameEnd => {
                    self.phase = MatchPhase::Ended;
                    self.winner = self.leading_team();
                    if let Some(w) = self.winner {
                        self.log.push(MatchLog {
                            tick: self.tick,
                            kind: LogKind::Win { team: w },
                        });
                    }
                }
                _ => {}
            }
        }
    }

    fn destroy_all_beds(&mut self) {
        let beds: Vec<_> = self
            .arena
            .live
            .iter()
            .filter(|(_, b)| b.is_bed())
            .map(|(p, _)| *p)
            .collect();
        for pos in beds {
            self.arena.live.insert(pos, BwBlock::Air);
        }
    }

    fn tick_generators(&mut self) {
        let diamond_tier = DiamondTier::from_tick(self.tick);
        let emerald_tier = EmeraldTier::from_tick(self.tick);
        let mut d_i = 0;
        let mut e_i = 0;
        for i in 0..self.generators.len() {
            match self.generators[i].kind {
                GenKind::Forge(team) => {
                    let forge = self.teams[team.id() as usize].upgrades.forge;
                    let drops = self.teams[team.id() as usize].forge.tick(forge);
                    let in_range: Vec<usize> = self
                        .players
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| {
                            p.is_alive()
                                && p.team == team
                                && p.distance_to_point(
                                    self.generators[i].x,
                                    self.generators[i].y,
                                    self.generators[i].z,
                                ) <= FORGE_SPLIT_RADIUS
                        })
                        .map(|(idx, _)| idx)
                        .collect();
                    let mut ground_iron = self.generators[i].ground_iron;
                    let mut ground_gold = self.generators[i].ground_gold;
                    let mut ground_emerald = self.generators[i].ground_emerald;
                    let grants = split_or_ground(
                        &drops,
                        in_range.len(),
                        &mut ground_iron,
                        &mut ground_gold,
                        &mut ground_emerald,
                    );
                    self.generators[i].ground_iron = ground_iron;
                    self.generators[i].ground_gold = ground_gold;
                    self.generators[i].ground_emerald = ground_emerald;
                    for (player_idx, grant) in in_range.into_iter().zip(grants) {
                        for drop in grant {
                            if drop.currency == Currency::Iron {
                                self.iron_spawned =
                                    self.iron_spawned.saturating_add(u32::from(drop.amount));
                            }
                            self.players[player_idx]
                                .inv
                                .add_currency(drop.currency, drop.amount);
                            self.players[player_idx].note_pickup(drop.currency, drop.amount);
                        }
                    }
                    self.pickup_ground(i);
                }
                GenKind::Diamond => {
                    self.diamond_clocks[d_i]
                        .tick_diamond(diamond_tier, &mut self.generators[i].ground_diamond);
                    d_i += 1;
                    self.pickup_ground(i);
                }
                GenKind::Emerald => {
                    self.emerald_clocks[e_i]
                        .tick_emerald(emerald_tier, &mut self.generators[i].ground_emerald);
                    e_i += 1;
                    self.pickup_ground(i);
                }
            }
        }
    }

    fn pickup_ground(&mut self, gen_idx: usize) {
        let (gx, gy, gz) = (
            self.generators[gen_idx].x,
            self.generators[gen_idx].y,
            self.generators[gen_idx].z,
        );
        let team_filter = match self.generators[gen_idx].kind {
            GenKind::Forge(t) => Some(t),
            _ => None,
        };
        for p in &mut self.players {
            if !p.is_alive() {
                continue;
            }
            if let Some(team) = team_filter
                && p.team != team
            {
                continue;
            }
            if p.distance_to_point(gx, gy, gz) > FORGE_SPLIT_RADIUS {
                continue;
            }
            let mut iron = self.generators[gen_idx].ground_iron;
            let mut gold = self.generators[gen_idx].ground_gold;
            let mut diamond = self.generators[gen_idx].ground_diamond;
            let mut emerald = self.generators[gen_idx].ground_emerald;
            if iron > 0 {
                self.iron_spawned = self.iron_spawned.saturating_add(u32::from(iron));
                p.inv.add_currency(Currency::Iron, iron);
                p.note_pickup(Currency::Iron, iron);
                iron = 0;
            }
            if gold > 0 {
                p.inv.add_currency(Currency::Gold, gold);
                p.note_pickup(Currency::Gold, gold);
                gold = 0;
            }
            if diamond > 0 {
                p.inv.add_currency(Currency::Diamond, diamond);
                p.note_pickup(Currency::Diamond, diamond);
                diamond = 0;
            }
            if emerald > 0 {
                p.inv.add_currency(Currency::Emerald, emerald);
                p.note_pickup(Currency::Emerald, emerald);
                emerald = 0;
            }
            self.generators[gen_idx].ground_iron = iron;
            self.generators[gen_idx].ground_gold = gold;
            self.generators[gen_idx].ground_diamond = diamond;
            self.generators[gen_idx].ground_emerald = emerald;
        }
    }

    fn tick_players(&mut self) {
        let void_y = self.arena.void_y;
        let n = self.players.len();
        for i in 0..n {
            if !self.players[i].is_alive() {
                self.players[i].tick_effects();
                continue;
            }
            if self.players[i].bot {
                self.players[i].x += self.players[i].vx;
                self.players[i].z += self.players[i].vz;
                self.players[i].vx *= 0.6;
                self.players[i].vz *= 0.6;
                let p = &self.players[i];
                let (y, vy, on_ground) =
                    crate::ai::apply_vertical(&self.arena, p.x, p.y, p.z, p.vy);
                let p = &mut self.players[i];
                p.y = y;
                p.vy = vy;
                p.on_ground = on_ground;
            }
            let at_base = self.near_own_base(i);
            let heal = self.teams[self.players[i].team.id() as usize]
                .upgrades
                .heal_pool;
            heal_tick(&mut self.players[i], heal, at_base);
            if self.arena.is_void(self.players[i].y) || self.players[i].y < f64::from(void_y) {
                let killer = self.combat_log_killer(i);
                self.kill(i, killer, "void");
            }
            self.players[i].tick_effects();
        }
    }

    fn near_own_base(&self, idx: usize) -> bool {
        let p = &self.players[idx];
        let spawn = self.map.team(p.team).spawn;
        p.distance_to_point(spawn.x, spawn.y, spawn.z) < 12.0
    }

    fn tick_traps(&mut self) {
        let n = self.players.len();
        for i in 0..n {
            if !self.players[i].is_alive() || self.players[i].magic_milk > 0 {
                continue;
            }
            let team = self.players[i].team;
            for other in TeamColor::ALL {
                if other == team {
                    continue;
                }
                let spawn = self.map.team(other).spawn;
                if self.players[i].distance_to_point(spawn.x, spawn.y, spawn.z) > 8.0 {
                    continue;
                }
                if let Some(trigger) = self.teams[other.id() as usize]
                    .upgrades
                    .traps
                    .trigger_next()
                {
                    self.apply_trap(i, other, trigger);
                }
            }
        }
    }

    fn apply_trap(&mut self, idx: usize, owner: TeamColor, trigger: TrapTrigger) {
        self.broadcasts
            .push(format!("{} trap triggered!", owner.name()));
        match trigger {
            TrapTrigger::ItsATrap {
                blindness_slowness_ticks,
            } => {
                self.players[idx].blindness = blindness_slowness_ticks;
            }
            TrapTrigger::Alarm { .. } => {
                self.players[idx].invis = 0;
            }
            TrapTrigger::MinerFatigue { ticks } => {
                self.players[idx].mining_fatigue = ticks;
            }
            TrapTrigger::CounterOffensive { speed_jump_ticks } => {
                for p in &mut self.players {
                    if p.team == owner && p.is_alive() {
                        p.speed = speed_jump_ticks;
                        p.jump = speed_jump_ticks;
                    }
                }
            }
        }
    }

    pub fn kill(&mut self, victim: usize, killer: Option<usize>, reason: &str) {
        if !self.players[victim].is_alive() {
            return;
        }
        let team = self.players[victim].team;
        let bed = self.teams[team.id() as usize].bed_alive;
        let pile = ResourcePile::from_inv(&self.players[victim].inv);
        self.players[victim].note_loss(pile);
        if let Some(k) = killer
            && k != victim
        {
            {
                let (vic, kil) = two_players(&mut self.players, victim, k);
                let stolen = vic.inv.steal_resources_into(&mut kil.inv);
                kil.note_loot(stolen);
            }
            self.players[k].kills += 1;
        }
        if reason == "void" {
            self.players[victim].void_deaths += 1;
        }
        let name = self.players[victim].name.clone();
        let final_kill = self.players[victim].die(bed);
        if final_kill {
            if let Some(k) = killer {
                self.players[k].final_kills += 1;
            }
            self.broadcasts
                .push(format!("{name} was FINAL KILLED ({reason})"));
            self.log.push(MatchLog {
                tick: self.tick,
                kind: LogKind::FinalKill {
                    name,
                    team,
                    reason: reason.to_string(),
                },
            });
            if self.team_alive(team) == 0 {
                self.broadcasts.push(format!("{} eliminated!", team.name()));
                self.log.push(MatchLog {
                    tick: self.tick,
                    kind: LogKind::TeamEliminated { team },
                });
            }
        } else {
            self.broadcasts.push(format!("{name} died ({reason})"));
        }
    }

    pub fn break_bed(&mut self, breaker: usize, pos: (i32, i32, i32)) -> BreakResult {
        let team = self.players[breaker].team;
        let result = self.arena.try_break(pos, Some(team), false);
        if let BreakResult::Bed(victim) = result {
            self.teams[victim.id() as usize].bed_alive = false;
            self.players[breaker].beds += 1;
            let by = self.players[breaker].name.clone();
            self.broadcasts
                .push(format!("{} BED DESTROYED by {by}!", victim.name()));
            self.log.push(MatchLog {
                tick: self.tick,
                kind: LogKind::BedDestroyed { team: victim, by },
            });
        }
        result
    }

    pub fn place_block(&mut self, idx: usize, pos: (i32, i32, i32), block: BwBlock) -> bool {
        if !self.players[idx].is_alive() {
            return false;
        }
        let ok = self.arena.set_player_block(pos, block);
        if ok {
            self.players[idx].blocks_placed += 1;
        }
        ok
    }

    pub fn buy(&mut self, idx: usize, item: ShopItem) -> BuyResult {
        let team = self.players[idx].team;
        if self.players[idx].bot {
            let shop = self.map.team(team).shop;
            let dist = self.players[idx].distance_to_point(shop.x, shop.y, shop.z);
            let ticks = self.players[idx].shop_ticks;
            if dist > SHOP_BUY_RANGE || ticks < SHOP_MIN_TICKS {
                let price = item.price();
                let have = self.players[idx].inv.currency(price.currency);
                return BuyResult::CannotAfford { price, have };
            }
        }
        let before = ResourcePile::from_inv(&self.players[idx].inv);
        let result = shop::buy(&mut self.players[idx].inv, item, team);
        if result == BuyResult::Bought {
            let after = ResourcePile::from_inv(&self.players[idx].inv);
            let p = &mut self.players[idx];
            p.shop_buys += 1;
            p.note_spend(Currency::Iron, before.iron.saturating_sub(after.iron));
            p.note_spend(Currency::Gold, before.gold.saturating_sub(after.gold));
            p.note_spend(
                Currency::Diamond,
                before.diamond.saturating_sub(after.diamond),
            );
            p.note_spend(
                Currency::Emerald,
                before.emerald.saturating_sub(after.emerald),
            );
            p.blocks_bought = p
                .blocks_bought
                .saturating_add(u32::from(shop_block_count(item)));
            if p.bot {
                let shop = self.map.team(team).shop;
                let dist = p.distance_to_point(shop.x, shop.y, shop.z);
                p.max_shop_buy_dist = p.max_shop_buy_dist.max(dist);
                p.min_shop_buy_ticks = Some(
                    p.min_shop_buy_ticks
                        .map_or(p.shop_ticks, |t| t.min(p.shop_ticks)),
                );
                if !p.visited_forge {
                    p.shop_buys_without_forge += 1;
                }
                p.swinging = true;
            }
        }
        result
    }

    pub fn buy_upgrade(&mut self, idx: usize, kind: UpgradeKind) -> UpgradeBuy {
        if self.players[idx].bot {
            let npc = self.map.team(self.players[idx].team).upgrades;
            let dist = self.players[idx].distance_to_point(npc.x, npc.y, npc.z);
            let ticks = self.players[idx].upgrade_ticks;
            if dist > UPGRADE_BUY_RANGE || ticks < UPGRADE_MIN_TICKS {
                let have = self.players[idx].inv.diamond;
                return UpgradeBuy::CannotAfford {
                    price: crate::catalog::Price::diamond(have.max(1)),
                    have,
                };
            }
        }
        let before = ResourcePile::from_inv(&self.players[idx].inv);
        let team = self.players[idx].team.id() as usize;
        let inv = &mut self.players[idx].inv;
        let up = &mut self.teams[team].upgrades;
        let result = match kind {
            UpgradeKind::Sharpness => up.buy_sharpness(inv),
            UpgradeKind::Protection => up.buy_protection(inv),
            UpgradeKind::ManiacMiner => up.buy_maniac(inv),
            UpgradeKind::Forge => up.buy_forge(inv),
            UpgradeKind::HealPool => up.buy_heal_pool(inv),
            UpgradeKind::DragonBuff => up.buy_dragon_buff(inv),
            UpgradeKind::Trap(t) => up.buy_trap(inv, t),
        };
        if result == UpgradeBuy::Bought {
            let team_color = self.players[idx].team;
            self.log.push(MatchLog {
                tick: self.tick,
                kind: LogKind::Upgrade {
                    team: team_color,
                    kind,
                },
            });
            let after = ResourcePile::from_inv(&self.players[idx].inv);
            let p = &mut self.players[idx];
            p.upgrade_buys += 1;
            p.note_spend(Currency::Iron, before.iron.saturating_sub(after.iron));
            p.note_spend(Currency::Gold, before.gold.saturating_sub(after.gold));
            p.note_spend(
                Currency::Diamond,
                before.diamond.saturating_sub(after.diamond),
            );
            p.note_spend(
                Currency::Emerald,
                before.emerald.saturating_sub(after.emerald),
            );
            if p.bot {
                let npc = self.map.team(team_color).upgrades;
                let dist = p.distance_to_point(npc.x, npc.y, npc.z);
                p.max_upgrade_buy_dist = p.max_upgrade_buy_dist.max(dist);
                p.min_upgrade_buy_ticks = Some(
                    p.min_upgrade_buy_ticks
                        .map_or(p.upgrade_ticks, |t| t.min(p.upgrade_ticks)),
                );
                p.swinging = true;
            }
        }
        result
    }

    pub fn melee(&mut self, attacker: usize, victim: usize) {
        if attacker == victim {
            return;
        }
        let atk_team = self.players[attacker].team.id() as usize;
        let def_team = self.players[victim].team.id() as usize;
        let atk_up = self.teams[atk_team].upgrades.clone();
        let def_up = self.teams[def_team].upgrades.clone();
        let dmg = {
            let (atk, vic) = two_players(&mut self.players, attacker, victim);
            melee_hit(atk, vic, &atk_up, &def_up)
        };
        if dmg > 0.0 {
            self.tag_hit(attacker, victim);
        }
        if dmg > 0.0 && self.players[victim].health <= 0.0 {
            self.kill(victim, Some(attacker), "melee");
        }
    }

    pub fn bow(&mut self, attacker: usize, victim: usize, charged: bool) {
        if attacker == victim {
            return;
        }
        let dmg = {
            let (atk, vic) = two_players(&mut self.players, attacker, victim);
            crate::combat::bow_hit(atk, vic, charged)
        };
        if dmg > 0.0 {
            self.tag_hit(attacker, victim);
        }
        if dmg > 0.0 && self.players[victim].health <= 0.0 {
            self.kill(victim, Some(attacker), "bow");
        }
    }

    pub fn tag_hit(&mut self, attacker: usize, victim: usize) {
        if attacker == victim || attacker >= self.players.len() || victim >= self.players.len() {
            return;
        }
        if self.players[attacker].team == self.players[victim].team {
            return;
        }
        self.players[victim].last_attacker = Some(attacker);
        self.players[victim].last_hit_tick = self.tick;
    }

    /// Credit a void death to whoever last hit this player (Hypixel combat log).
    #[must_use]
    pub fn combat_log_killer(&self, victim: usize) -> Option<usize> {
        let p = &self.players[victim];
        let attacker = p.last_attacker?;
        if self.tick.saturating_sub(p.last_hit_tick) > COMBAT_LOG_TICKS {
            return None;
        }
        if attacker == victim || attacker >= self.players.len() {
            return None;
        }
        if self.players[attacker].team == p.team {
            return None;
        }
        Some(attacker)
    }

    pub fn launch_fireball(&mut self, idx: usize) -> bool {
        if self.players[idx].inv.fireball == 0 {
            return false;
        }
        self.players[idx].inv.fireball -= 1;
        let (x, y, z) = self.players[idx].pos();
        let yaw = f64::from(self.players[idx].yaw).to_radians();
        let tx = (x - yaw.sin() * 3.0).round() as i32;
        let ty = y.round() as i32;
        let tz = (z + yaw.cos() * 3.0).round() as i32;
        self.arena.explode((tx, ty, tz), 2);
        let n = self.players.len();
        for j in 0..n {
            if self.players[j].distance_to_point(f64::from(tx), f64::from(ty), f64::from(tz)) < 4.0
            {
                fireball_knockback(&self.players[idx].clone(), &mut self.players[j]);
                self.tag_hit(idx, j);
            }
        }
        true
    }

    pub fn place_tnt(&mut self, idx: usize, pos: (i32, i32, i32)) -> bool {
        if self.players[idx].inv.tnt == 0 {
            return false;
        }
        self.players[idx].inv.tnt -= 1;
        self.arena.explode(pos, 3);
        let n = self.players.len();
        for j in 0..n {
            if self.players[j].distance_to_point(
                f64::from(pos.0),
                f64::from(pos.1),
                f64::from(pos.2),
            ) < 5.0
            {
                self.tag_hit(idx, j);
            }
        }
        true
    }

    fn check_win(&mut self) {
        if self.phase == MatchPhase::Ended {
            return;
        }
        let standing: Vec<_> = TeamColor::ALL
            .iter()
            .copied()
            .filter(|t| self.team_alive(*t) > 0)
            .collect();
        if standing.len() == 1 {
            self.winner = standing.first().copied();
            self.phase = MatchPhase::Ended;
            if let Some(w) = self.winner {
                self.broadcasts.push(format!("{} wins!", w.name()));
                self.log.push(MatchLog {
                    tick: self.tick,
                    kind: LogKind::Win { team: w },
                });
            }
        }
    }

    /// Rank for Game End: bed, alive, final kills, kills, beds broken, then a seed mix.
    #[must_use]
    pub fn team_rank_key(&self, team: TeamColor) -> (u8, usize, u32, u32, u32, u64) {
        let bed = u8::from(self.teams[team.id() as usize].bed_alive);
        let alive = self.team_alive(team);
        let mut finals = 0;
        let mut kills = 0;
        let mut beds = 0;
        for p in &self.players {
            if p.team != team {
                continue;
            }
            finals += p.final_kills;
            kills += p.kills;
            beds += p.beds;
        }
        let tie = self
            .seed
            .rotate_left(u32::from(team.id()).saturating_mul(7))
            ^ 0x9E37_79B9_7F4A_7C15;
        (bed, alive, finals, kills, beds, tie)
    }

    fn leading_team(&self) -> Option<TeamColor> {
        TeamColor::ALL
            .iter()
            .copied()
            .max_by_key(|t| self.team_rank_key(*t))
    }

    pub fn reset_arena(&mut self) {
        self.arena.reset();
        for team in &mut self.teams {
            *team = TeamRuntime::new(team.color);
        }
        self.tick = 0;
        self.phase = MatchPhase::Waiting;
        self.winner = None;
        self.generators = self.map.generators();
        self.diamond_clocks = self
            .generators
            .iter()
            .filter(|g| matches!(g.kind, GenKind::Diamond))
            .map(|_| SharedGenClock::default())
            .collect();
        self.emerald_clocks = self
            .generators
            .iter()
            .filter(|g| matches!(g.kind, GenKind::Emerald))
            .map(|_| SharedGenClock::default())
            .collect();
        self.plans = Default::default();
    }

    #[must_use]
    pub fn status_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("Map: {}", self.map.name),
            format!("Phase: {:?}", self.phase),
        ];
        if let Some(next) = timeline::next_event(self.tick) {
            lines.push(format!(
                "Next: {} in {}s",
                next.event.name(),
                next.ticks_left / 20
            ));
        }
        for team in TeamColor::ALL {
            let bed = if self.teams[team.id() as usize].bed_alive {
                "BED"
            } else {
                "X"
            };
            lines.push(format!(
                "{} {} alive {}",
                team.name(),
                bed,
                self.team_alive(team)
            ));
        }
        lines
    }

    #[must_use]
    pub fn snapshot(&self) -> MatchSnapshot {
        MatchSnapshot {
            tick: self.tick,
            phase: self.phase,
            winner: self.winner,
            players: self.players.len(),
            bots: self.players.iter().filter(|p| p.bot).count(),
            beds: TeamColor::ALL.map(|t| self.teams[t.id() as usize].bed_alive),
            placed_blocks: self.arena.player_placed.len(),
        }
    }

    pub fn player_by_id(&self, id: PlayerId) -> Option<usize> {
        self.players.iter().position(|p| p.id == id)
    }

    pub fn player_by_name(&self, name: &str) -> Option<usize> {
        self.players.iter().position(|p| p.name == name)
    }
}

#[derive(Debug, Clone)]
pub struct MatchLog {
    pub tick: u64,
    pub kind: LogKind,
}

#[derive(Debug, Clone)]
pub enum LogKind {
    BedDestroyed {
        team: TeamColor,
        by: String,
    },
    FinalKill {
        name: String,
        team: TeamColor,
        reason: String,
    },
    TeamEliminated {
        team: TeamColor,
    },
    Timeline(GameEvent),
    Upgrade {
        team: TeamColor,
        kind: UpgradeKind,
    },
    Win {
        team: TeamColor,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeKind {
    Sharpness,
    Protection,
    ManiacMiner,
    Forge,
    HealPool,
    DragonBuff,
    Trap(TrapKind),
}

#[derive(Debug, Clone, Copy)]
pub struct MatchSnapshot {
    pub tick: u64,
    pub phase: MatchPhase,
    pub winner: Option<TeamColor>,
    pub players: usize,
    pub bots: usize,
    pub beds: [bool; 4],
    pub placed_blocks: usize,
}

/// Hypixel sidebar: date, one event countdown, four teams, personal stats, footer.
#[must_use]
pub fn scoreboard_rows(m: &BwMatch, viewer: Option<usize>) -> Vec<String> {
    scoreboard_rows_at(m, viewer, &sidebar_date())
}

#[must_use]
pub fn scoreboard_rows_at(m: &BwMatch, viewer: Option<usize>, date: &str) -> Vec<String> {
    let mut rows = Vec::new();
    rows.push(format!("{date} bw01"));
    rows.push(String::new());
    if let Some(next) = timeline::next_event(m.tick) {
        rows.push(format!(
            "{} in {}",
            next.event.sidebar_name(),
            fmt_mmss(next.ticks_left)
        ));
    }
    rows.push(String::new());
    let you = viewer.map(|i| m.players[i].team);
    for team in TeamColor::ALL {
        let alive = m.team_alive(team);
        let status = if m.teams[team.id() as usize].bed_alive {
            "\u{2713}".to_string()
        } else if alive > 0 {
            alive.to_string()
        } else {
            "\u{2717}".to_string()
        };
        let mut line = format!("{} {}: {status}", team.letter(), team.name());
        if you == Some(team) {
            line.push_str(" YOU");
        }
        rows.push(line);
    }
    rows.push(String::new());
    let (kills, finals, beds) = viewer
        .and_then(|i| m.players.get(i))
        .map(|p| (p.kills, p.final_kills, p.beds))
        .unwrap_or((0, 0, 0));
    rows.push(format!("Kills: {kills}"));
    rows.push(format!("Final Kills: {finals}"));
    rows.push(format!("Beds Broken: {beds}"));
    rows.push(String::new());
    rows.push("pumpkin.bedwars".to_string());
    rows
}

#[must_use]
pub fn sidebar_date() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let (y, mo, d) = civil_from_unix_days((secs / 86_400) as i64);
    format!("{mo:02}/{d:02}/{}", y.rem_euclid(100))
}

fn civil_from_unix_days(days: i64) -> (i32, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_097) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y as i32, m as u32, d as u32)
}

fn fmt_mmss(ticks: u64) -> String {
    let s = ticks / 20;
    format!("{}:{:02}", s / 60, s % 60)
}

fn shop_block_count(item: ShopItem) -> u16 {
    match item {
        ShopItem::Wool
        | ShopItem::Terracotta
        | ShopItem::BlastProofGlass
        | ShopItem::EndStone
        | ShopItem::Ladder
        | ShopItem::OakPlanks
        | ShopItem::Obsidian => u16::from(item.amount()),
        _ => 0,
    }
}

fn two_players(players: &mut [Combatant], a: usize, b: usize) -> (&mut Combatant, &mut Combatant) {
    if a < b {
        let (left, right) = players.split_at_mut(b);
        (&mut left[a], &mut right[0])
    } else {
        let (left, right) = players.split_at_mut(a);
        (&mut right[0], &mut left[b])
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::BotDifficulty;
    use crate::map::builtin_map;
    use std::fmt::Write as _;

    fn first_of(m: &BwMatch, team: TeamColor) -> usize {
        m.players.iter().position(|p| p.team == team).unwrap_or(0)
    }

    fn started() -> BwMatch {
        let (map, arena) = builtin_map("test");
        let mut cfg = BedwarsConfig::default();
        cfg.bot_fill = BotFillMode::Fill;
        cfg.bot_difficulty = BotDifficulty::Hard;
        let mut m = BwMatch::new(map, arena, cfg);
        m.start();
        m
    }

    #[test]
    fn eastwood_is_the_default_map_with_four_bases() {
        assert_eq!(crate::DEFAULT_MAP, "eastwood");
        let map = crate::map::MapConfig::bundled("eastwood").expect("bundled eastwood");
        for color in TeamColor::ALL {
            let t = map.team(color);
            assert!(t.bed.y > 50.0, "{color:?} bed {:?}", t.bed);
            assert!(t.spawn.y > 50.0, "{color:?} spawn {:?}", t.spawn);
            assert!(t.forge.y > 50.0, "{color:?} forge {:?}", t.forge);
            assert!(t.shop.y > 50.0, "{color:?} shop {:?}", t.shop);
            assert!(t.upgrades.y > 50.0, "{color:?} upgrades {:?}", t.upgrades);
            assert!(
                (t.spawn.x - t.bed.x).abs() + (t.spawn.z - t.bed.z).abs() < 16.0,
                "{color:?} bed should sit on the island with spawn"
            );
        }
    }

    #[test]
    fn start_moves_humans_and_bots_to_safe_team_spawns() {
        let (map, arena) = builtin_map("start");
        let mut cfg = BedwarsConfig::default();
        cfg.bot_fill = BotFillMode::Fill;
        let mut m = BwMatch::new(map, arena, cfg);
        m.add_player(Combatant::new(
            "Synvox".to_string(),
            TeamColor::Red,
            false,
            BotRole::Bridger,
            BotDifficulty::Normal,
            (0.0, 0.0, 0.0),
        ));
        assert_eq!(m.phase, MatchPhase::Waiting);
        m.start();
        assert_eq!(m.phase, MatchPhase::Playing);
        assert_eq!(m.players.len(), 16);
        assert_eq!(m.players.iter().filter(|p| p.bot).count(), 15);
        for p in &m.players {
            let feet = (p.x.floor() as i32, p.y.floor() as i32, p.z.floor() as i32);
            assert!(
                crate::live_world::is_safe_standing(&m.arena, feet.0, feet.1, feet.2),
                "{} suffocates at {feet:?}",
                p.name
            );
            let island = m.map.team(p.team).spawn;
            assert!(
                (p.x - island.x).abs() < 1e-9
                    && (p.y - island.y).abs() < 1e-9
                    && (p.z - island.z).abs() < 1e-9,
                "{} must spawn on exact {} pad {:?}, got ({}, {}, {})",
                p.name,
                p.team.name(),
                island.xyz(),
                p.x,
                p.y,
                p.z
            );
            assert_eq!((p.spawn_x, p.spawn_y, p.spawn_z), island.xyz());
        }
        let human = m.players.iter().find(|p| !p.bot).unwrap();
        assert_eq!(human.team, TeamColor::Red);
        assert_ne!(human.y, 0.0);
    }

    #[test]
    fn start_after_stop_replaces_leftover_bots_with_fresh_uuids() {
        let (map, arena) = builtin_map("restart");
        let mut cfg = BedwarsConfig::default();
        cfg.bot_fill = BotFillMode::Fill;
        let mut m = BwMatch::new(map, arena, cfg);
        m.add_player(Combatant::new(
            "BedwarsSmoke".to_string(),
            TeamColor::Red,
            false,
            BotRole::Bridger,
            BotDifficulty::Normal,
            (0.0, 0.0, 0.0),
        ));
        m.start();
        let first: Vec<_> = m.players.iter().filter(|p| p.bot).map(|p| p.id).collect();
        assert_eq!(first.len(), 15);
        m.stop();
        m.reset_arena();
        assert_eq!(m.phase, MatchPhase::Waiting);
        m.start();
        let second: Vec<_> = m.players.iter().filter(|p| p.bot).map(|p| p.id).collect();
        assert_eq!(second.len(), 15);
        assert_eq!(m.players.iter().filter(|p| !p.bot).count(), 1);
        assert!(
            first.iter().all(|id| !second.contains(id)),
            "bot UUIDs must be unique each /bw start so live PLAYER puppets can spawn"
        );
        for p in m
            .players
            .iter()
            .filter(|p| p.bot && p.team == TeamColor::Red)
        {
            let spawn = m.map.team(TeamColor::Red).spawn;
            assert_eq!((p.x, p.y, p.z), (spawn.x, spawn.y, spawn.z));
            assert!(p.is_alive());
        }
    }

    #[test]
    fn fill_is_four_v_four() {
        let m = started();
        assert_eq!(m.players.len(), 16);
        for t in TeamColor::ALL {
            assert_eq!(m.team_size(t), 4);
            assert!(m.teams[t.id() as usize].bed_alive);
            let roles: Vec<_> = m
                .players
                .iter()
                .filter(|p| p.team == t)
                .map(|p| p.home_role)
                .collect();
            assert!(roles.contains(&BotRole::Builder));
            assert!(roles.contains(&BotRole::Bridger));
            assert!(roles.contains(&BotRole::Attacker));
            assert!(roles.contains(&BotRole::Gatherer));
        }
    }

    #[test]
    fn bots_stay_active_on_builtin() {
        let mut m = started();
        let mut idle = 0u32;
        let mut total = 0u32;
        for _ in 0..240 {
            let snap: Vec<_> = m
                .players
                .iter()
                .map(|p| (p.x, p.z, p.blocks_placed, p.shop_buys, p.idle_ticks))
                .collect();
            m.tick_once();
            for (i, p) in m.players.iter().enumerate() {
                if !p.bot || !p.is_alive() {
                    continue;
                }
                total += 1;
                let (x, z, placed, buys, _) = snap[i];
                let spot = m.map.team(p.team);
                let at_forge = p.distance_to_point(spot.forge.x, spot.forge.y, spot.forge.z) < 2.5;
                let at_shop = p.distance_to_point(spot.shop.x, spot.shop.y, spot.shop.z) <= 3.5;
                let at_up =
                    p.distance_to_point(spot.upgrades.x, spot.upgrades.y, spot.upgrades.z) <= 3.5;
                if (p.x - x).hypot(p.z - z) < 0.04
                    && p.blocks_placed == placed
                    && p.shop_buys == buys
                    && !at_forge
                    && !at_shop
                    && !at_up
                    && !p.swinging
                {
                    idle += 1;
                }
            }
        }
        assert!(idle * 5 < total * 3, "bots idle too often: {idle}/{total}");
        assert_eq!(m.players.iter().filter(|p| p.bot).count(), 16);
    }

    #[test]
    fn own_bed_protected_enemy_breaks() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let bed = m.map.team(TeamColor::Red).bed.block();
        assert_eq!(m.break_bed(red, bed), BreakResult::OwnBed);
        let blue = first_of(&m, TeamColor::Blue);
        assert_eq!(m.break_bed(blue, bed), BreakResult::Bed(TeamColor::Red));
        assert!(!m.teams[TeamColor::Red.id() as usize].bed_alive);
        m.kill(red, Some(blue), "test");
        assert!(m.players[red].is_eliminated());
        assert!(m.players[blue].final_kills >= 1);
    }

    #[test]
    fn player_blocks_only() {
        let mut m = started();
        let i = 0;
        let pos = (
            m.players[i].x as i32,
            m.players[i].y as i32,
            m.players[i].z as i32 + 2,
        );
        m.players[i].inv.wool = 16;
        assert!(m.place_block(i, pos, BwBlock::Wool(m.players[i].team)));
        let island = m.map.team(m.players[i].team).spawn;
        let map_pos = (island.x as i32, island.y as i32 - 1, island.z as i32);
        assert_eq!(
            m.arena.try_break(map_pos, Some(m.players[i].team), false),
            BreakResult::MapProtected
        );
        m.reset_arena();
        assert_eq!(m.arena.get(pos), BwBlock::Air);
        assert!(m.arena.player_placed.is_empty());
    }

    #[test]
    fn human_placed_bed_defense_survives_friendly_bots() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        m.players[red].bot = false;
        m.players[red].inv.wool = 64;
        let bed = m.map.team(TeamColor::Red).bed.block();
        let cells = crate::ai::bed_defense_cells(&m.arena, bed);
        let mut placed = Vec::new();
        for pos in cells {
            if m.arena.get(pos).is_air() && m.place_block(red, pos, BwBlock::Wool(TeamColor::Red)) {
                placed.push(pos);
            }
        }
        assert!(
            !placed.is_empty(),
            "human should place wool around the team bed"
        );
        for _ in 0..400 {
            m.tick_once();
        }
        for pos in &placed {
            assert!(
                m.arena.player_placed.contains(pos),
                "friendly bots mined human bed defense at {pos:?}"
            );
            assert_eq!(
                m.arena.get(*pos),
                BwBlock::Wool(TeamColor::Red),
                "own-team wool at {pos:?} was overwritten"
            );
        }
        let blue = first_of(&m, TeamColor::Blue);
        assert_eq!(
            m.arena
                .try_break(placed[0], Some(m.players[blue].team), false),
            BreakResult::Broken(BwBlock::Wool(TeamColor::Red))
        );
    }

    #[test]
    fn forge_gives_iron() {
        let mut m = started();
        let i = 0;
        let team = m.players[i].team;
        let forge = m.map.team(team).forge;
        m.players[i].set_pos(forge.x, forge.y, forge.z);
        for _ in 0..20 {
            m.tick_once();
        }
        assert!(m.players[i].inv.iron >= 2);
    }

    #[test]
    fn melee_connects_on_the_same_island() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let blue = first_of(&m, TeamColor::Blue);
        let spawn = m.map.team(TeamColor::Red).spawn;
        m.players[red].set_pos(spawn.x, spawn.y, spawn.z);
        m.players[blue].set_pos(spawn.x + 1.2, spawn.y, spawn.z);
        m.players[red].attack_cooldown = 0;
        m.players[blue].attack_cooldown = 0;
        for _ in 0..80 {
            m.melee(red, blue);
            if m.players[blue].health < crate::player::MAX_HEALTH {
                break;
            }
            m.players[red].attack_cooldown = 0;
        }
        assert!(m.players[blue].health < crate::player::MAX_HEALTH);
        assert!(m.players[red].attack_cooldown > 0);
    }

    #[test]
    fn game_end_ranks_bed_alive_first() {
        let mut m = started();
        m.teams[TeamColor::Red.id() as usize].bed_alive = false;
        assert!(m.team_rank_key(TeamColor::Blue) > m.team_rank_key(TeamColor::Red));
    }

    #[test]
    fn game_end_ranks_alive_count_next() {
        let mut m = started();
        for p in &mut m.players {
            if p.team == TeamColor::Red {
                p.life = LifeState::Eliminated;
            }
        }
        assert!(m.team_rank_key(TeamColor::Blue) > m.team_rank_key(TeamColor::Red));
        assert_eq!(m.team_alive(TeamColor::Red), 0);
    }

    #[test]
    fn game_end_tie_is_not_always_yellow() {
        let mut winners = rustc_hash::FxHashSet::default();
        for seed in 0..32u64 {
            let mut m = started();
            m.seed = seed;
            let w = TeamColor::ALL
                .iter()
                .copied()
                .max_by_key(|t| m.team_rank_key(*t));
            if let Some(team) = w {
                winners.insert(team);
            }
        }
        assert!(
            winners.len() > 1,
            "tie-break must not collapse to one team, got {winners:?}"
        );
    }

    #[test]
    fn game_end_ranks_final_kills_after_alive() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let blue = first_of(&m, TeamColor::Blue);
        m.players[red].final_kills = 3;
        m.players[blue].final_kills = 1;
        assert!(m.team_rank_key(TeamColor::Red) > m.team_rank_key(TeamColor::Blue));
    }

    #[test]
    fn last_hit_credits_a_void_kill() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let blue = first_of(&m, TeamColor::Blue);
        m.players[red].bot = false;
        m.players[blue].bot = false;
        let spawn = m.map.team(TeamColor::Red).spawn;
        m.players[red].set_pos(spawn.x, spawn.y, spawn.z);
        m.players[blue].set_pos(spawn.x + 1.0, spawn.y, spawn.z);
        m.players[red].attack_cooldown = 0;
        m.melee(red, blue);
        assert_eq!(m.players[blue].last_attacker, Some(red));
        m.players[blue].inv.iron = 12;
        m.players[blue].inv.gold = 4;
        m.players[blue].inv.diamond = 2;
        m.players[blue].inv.emerald = 1;
        m.players[blue].y = f64::from(m.arena.void_y) - 2.0;
        m.tick_once();
        assert!(m.players[blue].void_deaths >= 1);
        assert!(m.players[red].kills >= 1);
        assert_eq!(m.players[red].inv.iron, 12);
        assert_eq!(m.players[red].inv.gold, 4);
        assert_eq!(m.players[red].inv.diamond, 2);
        assert_eq!(m.players[red].inv.emerald, 1);
        assert_eq!(m.players[blue].inv.iron, 0);
        assert_eq!(m.players[blue].inv.gold, 0);
        assert_eq!(m.players[blue].inv.diamond, 0);
        assert_eq!(m.players[blue].inv.emerald, 0);
        assert!(!m.players[red].pending_kill_loot.is_empty());
    }

    #[test]
    fn falling_bot_y_decreases_monotonically_until_void() {
        let mut m = started();
        let i = m.players.iter().position(|p| p.bot).expect("bot");
        let team = m.players[i].team;
        let spawn = m.map.team(team).spawn;
        for (j, p) in m.players.iter_mut().enumerate() {
            if j == i {
                continue;
            }
            p.bot = false;
            p.set_pos(120.0, 80.0, 120.0);
        }
        m.players[i].set_pos(spawn.x, spawn.y, spawn.z);
        m.players[i].on_ground = true;
        m.players[i].vx = 0.0;
        m.players[i].vy = 0.0;
        m.players[i].vz = 0.0;
        let (ox, oz) = if spawn.x.abs() >= spawn.z.abs() {
            (spawn.x.signum(), 0.0)
        } else {
            (0.0, spawn.z.signum())
        };
        let mut fall_x = spawn.x;
        let mut fall_z = spawn.z;
        for _ in 0..64 {
            fall_x += ox * 0.5;
            fall_z += oz * 0.5;
            if crate::ai::aabb_ground_y(&m.arena, fall_x, spawn.y, fall_z).is_none() {
                break;
            }
        }
        m.players[i].set_pos(fall_x, spawn.y, fall_z);
        m.players[i].vx = ox * 0.35;
        m.players[i].vz = oz * 0.35;
        m.players[i].vy = 0.0;
        m.players[i].on_ground = false;
        let mut prev = m.players[i].y;
        let mut falling = false;
        let mut ticks = 0u32;
        while m.players[i].is_alive() && ticks < 800 {
            m.players[i].inv.wool = 0;
            m.players[i].inv.oak_planks = 0;
            m.players[i].inv.end_stone = 0;
            m.players[i].inv.terracotta = 0;
            m.players[i].inv.iron = 0;
            m.players[i].inv.gold = 0;
            m.tick_once();
            ticks += 1;
            if !m.players[i].is_alive() {
                break;
            }
            let y = m.players[i].y;
            let over_void = !m.players[i].on_ground
                && crate::ai::aabb_ground_y(&m.arena, m.players[i].x, y, m.players[i].z).is_none();
            if over_void {
                falling = true;
                assert!(
                    y <= prev + 1e-9,
                    "bot Y bobbed upward at tick {ticks}: {prev} -> {y} pos=({:.2},{:.2},{:.2})",
                    m.players[i].x,
                    y,
                    m.players[i].z
                );
            }
            prev = y;
        }
        assert!(falling, "bot never left the island ledge, ticks={ticks}");
        assert!(
            m.players[i].void_deaths >= 1,
            "bot should die to void after walking off, ticks={ticks} y={}",
            m.players[i].y
        );
    }

    #[test]
    fn bots_never_phase_into_solids_on_builtin() {
        let mut m = started();
        for tick in 0..1_200u32 {
            m.tick_once();
            for p in &m.players {
                if !p.bot || !p.is_alive() || !p.on_ground {
                    continue;
                }
                assert!(
                    !crate::ai::aabb_torso_overlaps_solid(&m.arena, p.x, p.y, p.z),
                    "bot {} phased at tick {tick} ({:.2},{:.2},{:.2})",
                    p.name,
                    p.x,
                    p.y,
                    p.z
                );
            }
        }
    }

    #[test]
    fn anvil_maps_have_zero_bot_phasing() {
        let dir = std::path::Path::new("/tmp/bedwars-maps");
        for name in ["dreamgrove", "eastwood"] {
            if !dir.join(name).join("region").is_dir() {
                continue;
            }
            let (map, arena) = crate::map::resolve_map(name, dir);
            let mut cfg = BedwarsConfig::default();
            cfg.bot_fill = BotFillMode::Fill;
            let mut m = BwMatch::new(map, arena, cfg);
            m.start();
            for tick in 0..600u32 {
                m.tick_once();
                for p in &m.players {
                    if !p.bot || !p.is_alive() || !p.on_ground {
                        continue;
                    }
                    assert!(
                        !crate::ai::aabb_torso_overlaps_solid(&m.arena, p.x, p.y, p.z),
                        "{name} bot {} phased at tick {tick} ({:.2},{:.2},{:.2}) block={:?} floor={:?}",
                        p.name,
                        p.x,
                        p.y,
                        p.z,
                        m.arena
                            .get((p.x.round() as i32, p.y.round() as i32, p.z.round() as i32)),
                        m.arena.get((
                            p.x.round() as i32,
                            p.y.round() as i32 - 1,
                            p.z.round() as i32
                        ))
                    );
                }
            }
        }
    }

    #[test]
    fn defender_places_a_hypixel_bed_shell() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let bed = m.map.team(TeamColor::Red).bed.block();
        let shells = crate::ai::bed_defense_cells(&m.arena, bed);
        assert!(
            (6..=10).contains(&shells.len()),
            "layer-1 shell should be ~8 cells, got {}",
            shells.len()
        );
        for (i, p) in m.players.iter_mut().enumerate() {
            if i == red {
                p.role = crate::player::BotRole::Builder;
                p.home_role = crate::player::BotRole::Builder;
                p.bot = true;
                p.inv.wool = 64;
                p.inv.oak_planks = 16;
                p.inv.end_stone = 16;
                let spawn = m.map.team(TeamColor::Red).spawn;
                p.set_pos(spawn.x, spawn.y, spawn.z);
                p.on_ground = true;
            } else {
                p.bot = false;
                p.set_pos(120.0, 80.0, 120.0);
            }
        }
        for _ in 0..1_200 {
            m.tick_once();
        }
        let covered = shells
            .iter()
            .filter(|pos| !m.arena.get(**pos).is_air())
            .count();
        assert!(
            covered >= 6,
            "defender covered {covered}/{} bed cells in 60s: {:?}",
            shells.len(),
            shells
                .iter()
                .map(|p| (p, m.arena.get(*p)))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn bots_spawn_and_respawn_on_exact_team_pad() {
        let mut m = started();
        for p in &m.players {
            let spawn = m.map.team(p.team).spawn;
            assert_eq!((p.x, p.y, p.z), (spawn.x, spawn.y, spawn.z));
            assert_eq!(
                (p.spawn_x, p.spawn_y, p.spawn_z),
                (spawn.x, spawn.y, spawn.z)
            );
            assert_eq!(p.inv.iron, 0);
            assert_eq!(p.inv.gold, 0);
            assert_eq!(p.inv.diamond, 0);
            assert_eq!(p.inv.emerald, 0);
            assert_eq!(p.inv.wool, 0);
            assert_eq!(p.inv.armor, crate::catalog::ArmorTier::Leather);
            assert_eq!(p.inv.pickaxe, crate::catalog::PickaxeTier::None);
        }
        let i = m.players.iter().position(|p| p.bot).expect("bot");
        let spawn = m.map.team(m.players[i].team).spawn;
        m.kill(i, None, "test");
        for _ in 0..crate::player::RESPAWN_TICKS {
            m.players[i].tick_effects();
        }
        assert!(m.players[i].is_alive());
        assert_eq!(
            (m.players[i].x, m.players[i].y, m.players[i].z),
            (spawn.x, spawn.y, spawn.z)
        );
    }

    #[test]
    fn eastwood_red_spawn_matches_ryan_pad() {
        let map = crate::map::MapConfig::bundled("eastwood").expect("eastwood");
        assert_eq!(
            (map.red.spawn.x, map.red.spawn.y, map.red.spawn.z),
            (0.5, 66.0, 67.5)
        );
        let dir = std::path::Path::new("/tmp/bedwars-maps");
        if !dir.join("eastwood/region").is_dir() {
            return;
        }
        let (map, arena) = crate::map::resolve_map("eastwood", dir);
        let mut cfg = BedwarsConfig::default();
        cfg.bot_fill = BotFillMode::Fill;
        let mut m = BwMatch::new(map, arena, cfg);
        m.start();
        let pad = m.map.team(TeamColor::Red).spawn;
        for p in m.players.iter().filter(|p| p.team == TeamColor::Red) {
            assert_eq!(
                (p.x, p.y, p.z),
                (pad.x, pad.y, pad.z),
                "{} must use exact loaded team.spawn {:?}",
                p.name,
                pad.xyz()
            );
        }
    }

    #[test]
    fn bot_shop_buys_require_linger_at_the_villager() {
        let mut m = started();
        let i = m.players.iter().position(|p| p.bot).expect("bot");
        m.players[i].inv.iron = 64;
        m.players[i].visited_forge = true;
        let far = m.map.team(m.players[i].team).spawn;
        m.players[i].set_pos(far.x + 20.0, far.y, far.z + 20.0);
        m.players[i].shop_ticks = 80;
        assert_ne!(
            m.buy(i, ShopItem::Wool),
            BuyResult::Bought,
            "remote buy must fail"
        );
        let shop = m.map.team(m.players[i].team).shop;
        m.players[i].set_pos(shop.x, shop.y, shop.z);
        m.players[i].shop_ticks = 49;
        assert_ne!(
            m.buy(i, ShopItem::Wool),
            BuyResult::Bought,
            "buy before 50 ticks at shop must fail"
        );
        m.players[i].shop_ticks = 50;
        assert_eq!(m.buy(i, ShopItem::Wool), BuyResult::Bought);
        assert!(m.players[i].min_shop_buy_ticks.unwrap() >= 50);
        assert!(m.players[i].max_shop_buy_dist <= 3.5);
        assert_eq!(m.players[i].inv.iron, 60);
        assert_eq!(m.players[i].inv.wool, 16);
        assert_eq!(m.players[i].iron_spent, 4);
        assert_eq!(m.players[i].blocks_bought, 16);
    }

    #[test]
    fn bots_visit_forge_then_shop_and_keep_economy() {
        let mut m = started();
        for _ in 0..2_400 {
            m.tick_once();
        }
        let mut shoppers = 0u32;
        for p in m.players.iter().filter(|p| p.bot) {
            if p.shop_buys > 0 {
                shoppers += 1;
                assert!(
                    p.shop_buys_without_forge == 0,
                    "{} bought before visiting the forge",
                    p.name
                );
                assert!(
                    p.min_shop_buy_ticks.unwrap_or(0) >= 50,
                    "{} shop linger {}",
                    p.name,
                    p.min_shop_buy_ticks.unwrap_or(0)
                );
                assert!(
                    p.max_shop_buy_dist <= 3.5,
                    "{} shop dist {}",
                    p.name,
                    p.max_shop_buy_dist
                );
            }
            if p.upgrade_buys > 0 {
                assert!(
                    p.min_upgrade_buy_ticks.unwrap_or(0) >= 40,
                    "{} upgrade linger {}",
                    p.name,
                    p.min_upgrade_buy_ticks.unwrap_or(0)
                );
                assert!(
                    p.max_upgrade_buy_dist <= 3.5,
                    "{} upgrade dist {}",
                    p.name,
                    p.max_upgrade_buy_dist
                );
            }
            assert!(
                p.iron_spent + u32::from(p.inv.iron) + p.iron_lost <= p.iron_picked,
                "{} iron spent={} have={} lost={} picked={}",
                p.name,
                p.iron_spent,
                p.inv.iron,
                p.iron_lost,
                p.iron_picked
            );
            assert!(
                p.gold_spent + u32::from(p.inv.gold) + p.gold_lost <= p.gold_picked,
                "{} gold ledger",
                p.name
            );
            assert!(
                p.diamond_spent + u32::from(p.inv.diamond) + p.diamond_lost <= p.diamond_picked,
                "{} diamond ledger",
                p.name
            );
            assert!(
                p.emerald_spent + u32::from(p.inv.emerald) + p.emerald_lost <= p.emerald_picked,
                "{} emerald ledger",
                p.name
            );
            assert!(
                p.blocks_placed <= p.blocks_bought,
                "{} placed {} bought {}",
                p.name,
                p.blocks_placed,
                p.blocks_bought
            );
        }
        assert!(shoppers > 0, "at least one bot should shop in two minutes");
        assert!(
            m.players.iter().any(|p| p.bot && p.iron_picked > 0),
            "bots must pick up forge iron"
        );
    }

    fn block_label(block: BwBlock) -> String {
        if let BwBlock::Map(id) = block {
            pumpkin_data::Block::from_state_id(pumpkin_data::BlockStateId::new_or_air(id))
                .name
                .to_string()
        } else {
            format!("{block:?}")
        }
    }

    fn column_dump(arena: &crate::arena::Arena, x: f64, y: f64, z: f64) -> String {
        let bx = x.floor() as i32;
        let by = y.round() as i32;
        let bz = z.floor() as i32;
        let mut parts = Vec::new();
        for dy in -1..=4 {
            let yy = by + dy;
            parts.push(format!("y{yy}={}", block_label(arena.get((bx, yy, bz)))));
        }
        format!("({bx},{bz}) {}", parts.join(" "))
    }

    #[test]
    fn eastwood_bots_leave_shop_at_floor_without_roof_float() {
        const TICKS: u32 = 2_400;
        const ISLAND: f64 = 16.0;
        const ALCOVE: f64 = 5.5;
        const ALCOVE_ABOVE: f64 = 2.45;
        const ISLAND_ABOVE: f64 = 3.05;
        const MAX_JUMP_UP: u32 = 10;
        let dir = std::path::Path::new("/tmp/bedwars-maps/eastwood");
        assert!(
            dir.join("region").is_dir(),
            "needs the fetched Eastwood Anvil world at {}/region",
            dir.display()
        );
        let map = crate::map::MapConfig::bundled("eastwood").expect("bundled eastwood");
        assert!(
            map.annotated,
            "Studio playtest uses annotated Eastwood pads"
        );
        assert_eq!(
            (map.red.shop.x, map.red.shop.y, map.red.shop.z),
            (-5.5, 66.0, 70.5)
        );
        assert_eq!(
            (map.red.spawn.x, map.red.spawn.y, map.red.spawn.z),
            (0.5, 66.0, 67.5)
        );
        let mut arena = crate::anvil::try_load_arena(dir, &map).expect("eastwood anvil");
        arena.void_y = map.void_y;
        assert!(
            arena.live.len() > 1_000,
            "must load the real Eastwood stamp, cells={}",
            arena.live.len()
        );
        let mut cfg = BedwarsConfig::default();
        cfg.bot_fill = BotFillMode::Fill;
        cfg.bot_difficulty = BotDifficulty::Hard;
        let mut m = BwMatch::new(map, arena, cfg);
        m.start();
        let n = m.players.len();
        assert_eq!(n, 16, "Fill must seat 16 bots");
        for p in &m.players {
            let spawn = m.map.team(p.team).spawn;
            assert_eq!(
                (p.x, p.y, p.z),
                (spawn.x, spawn.y, spawn.z),
                "{} must spawn on team.spawn",
                p.name
            );
        }

        let mut left_shop_floor = vec![false; n];
        let mut left_spawn_room = vec![false; n];
        let mut reached_exterior = vec![false; n];
        let mut corner_streak = vec![0u32; n];
        let mut max_corner = vec![0u32; n];
        let mut max_y_alcove = vec![f64::NEG_INFINITY; n];
        let mut max_y_island = vec![f64::NEG_INFINITY; n];
        let mut max_y_grounded = vec![f64::NEG_INFINITY; n];
        let mut lev_streak = vec![0u32; n];
        let mut max_lev = vec![0u32; n];
        eprintln!(
            "eastwood red shop {}",
            column_dump(
                &m.arena,
                m.map.red.shop.x,
                m.map.red.shop.y,
                m.map.red.shop.z
            )
        );

        for tick in 0..TICKS {
            m.tick_once();
            for (i, p) in m.players.iter().enumerate() {
                if !p.bot || !p.is_alive() {
                    continue;
                }
                let spawn = m.map.team(p.team).spawn;
                let shop = m.map.team(p.team).shop;
                let upgrades = m.map.team(p.team).upgrades;
                let bed = m.map.team(p.team).bed;
                let on_island = (p.x - spawn.x).hypot(p.z - spawn.z) < ISLAND;
                let in_alcove = (p.x - shop.x).hypot(p.z - shop.z) < ALCOVE
                    || (p.x - upgrades.x).hypot(p.z - upgrades.z) < ALCOVE;
                if on_island {
                    max_y_island[i] = max_y_island[i].max(p.y);
                    if p.on_ground {
                        max_y_grounded[i] = max_y_grounded[i].max(p.y);
                        assert!(
                            p.y <= spawn.y + ISLAND_ABOVE,
                            "tick {tick} {} standing on the base roof at ({:.2},{:.2},{:.2}) spawn_y={} {}",
                            p.name,
                            p.x,
                            p.y,
                            p.z,
                            spawn.y,
                            column_dump(&m.arena, p.x, p.y, p.z)
                        );
                    }
                }
                if in_alcove {
                    max_y_alcove[i] = max_y_alcove[i].max(p.y);
                    assert!(
                        p.y <= spawn.y + ALCOVE_ABOVE,
                        "tick {tick} {} floated in the shop/upgrades alcove at ({:.2},{:.2},{:.2}) spawn_y={} {}",
                        p.name,
                        p.x,
                        p.y,
                        p.z,
                        spawn.y,
                        column_dump(&m.arena, p.x, p.y, p.z)
                    );
                }
                if p.vy > 0.05 {
                    lev_streak[i] += 1;
                    max_lev[i] = max_lev[i].max(lev_streak[i]);
                    assert!(
                        lev_streak[i] <= MAX_JUMP_UP,
                        "tick {tick} {} levitated {} ticks vy={:.3} at ({:.2},{:.2},{:.2})",
                        p.name,
                        lev_streak[i],
                        p.vy,
                        p.x,
                        p.y,
                        p.z
                    );
                } else {
                    lev_streak[i] = 0;
                }
                if p.shop_buys > 0 {
                    let shop_xz = (p.x - shop.x).hypot(p.z - shop.z);
                    let bed_xz = (p.x - bed.x).hypot(p.z - bed.z);
                    let shop_to_bed = (shop.x - bed.x).hypot(shop.z - bed.z);
                    if shop_xz > 3.5 && bed_xz + 1.0 < shop_to_bed && (p.y - spawn.y).abs() < 0.8 {
                        left_shop_floor[i] = true;
                    }
                }
                let spawn_xz = (p.x - spawn.x).hypot(p.z - spawn.z);
                let bed_xz = (p.x - bed.x).hypot(p.z - bed.z);
                let to_bed_x = bed.x - spawn.x;
                let to_bed_z = bed.z - spawn.z;
                let to_bed_len = to_bed_x.hypot(to_bed_z).max(0.001);
                let toward_bed =
                    ((p.x - spawn.x) * to_bed_x + (p.z - spawn.z) * to_bed_z) / to_bed_len;
                if toward_bed > 6.0 || spawn_xz > 10.0 {
                    left_spawn_room[i] = true;
                }
                if bed_xz < 7.0 || spawn_xz > 12.0 {
                    reached_exterior[i] = true;
                }
                let on_ledge = on_island && p.y >= spawn.y + 0.85 && !in_alcove;
                if on_ledge {
                    corner_streak[i] += 1;
                    max_corner[i] = max_corner[i].max(corner_streak[i]);
                } else {
                    corner_streak[i] = 0;
                }
            }
        }

        let mut shoppers = 0u32;
        let mut teams_defended = 0u32;
        for team in TeamColor::ALL {
            let bed = m.map.team(team).bed.block();
            let shells = crate::ai::bed_defense_cells(&m.arena, bed);
            let covered = shells
                .iter()
                .filter(|pos| m.arena.player_placed.contains(*pos))
                .count();
            if covered >= 1 {
                teams_defended += 1;
            }
        }
        let bed_side_placed = m
            .arena
            .player_placed
            .iter()
            .filter(|pos| {
                TeamColor::ALL.iter().any(|team| {
                    let bed = m.map.team(*team).bed.block();
                    (pos.0 - bed.0).abs() <= 4
                        && (pos.1 - bed.1).abs() <= 2
                        && (pos.2 - bed.2).abs() <= 4
                })
            })
            .count();
        eprintln!(
            "eastwood 16 bots placed={} bed_side={bed_side_placed} player_placed={}",
            m.players.iter().map(|p| p.blocks_placed).sum::<u32>(),
            m.arena.player_placed.len()
        );
        let outward = m
            .arena
            .player_placed
            .iter()
            .filter(|pos| {
                TeamColor::ALL.iter().any(|team| {
                    let spawn = m.map.team(*team).spawn;
                    let dx = f64::from(pos.0) + 0.5 - spawn.x;
                    let dz = f64::from(pos.2) + 0.5 - spawn.z;
                    dx.hypot(dz) > 10.0
                })
            })
            .count();

        for (i, p) in m.players.iter().enumerate() {
            if !p.bot {
                continue;
            }
            assert!(
                p.visited_forge,
                "{} never reached team.forge (end {:.1},{:.1},{:.1})",
                p.name, p.x, p.y, p.z
            );
            assert!(
                max_lev[i] <= MAX_JUMP_UP,
                "{} upward streak {} (a jump is ~6 ticks)",
                p.name,
                max_lev[i]
            );
            if max_y_grounded[i].is_finite() {
                assert!(
                    max_y_grounded[i] <= m.map.team(p.team).spawn.y + ISLAND_ABOVE,
                    "{} standing y {:.2} spawn_y {}",
                    p.name,
                    max_y_grounded[i],
                    m.map.team(p.team).spawn.y
                );
            }
            if max_y_alcove[i].is_finite() {
                assert!(
                    max_y_alcove[i] <= m.map.team(p.team).spawn.y + ALCOVE_ABOVE,
                    "{} max alcove y {:.2} spawn_y {}",
                    p.name,
                    max_y_alcove[i],
                    m.map.team(p.team).spawn.y
                );
            }
            if p.shop_buys > 0 {
                shoppers += 1;
                assert!(
                    p.shop_buys_without_forge == 0,
                    "{} bought before the forge",
                    p.name
                );
                assert!(
                    p.min_shop_buy_ticks.unwrap_or(0) >= 50,
                    "{} shop linger {}",
                    p.name,
                    p.min_shop_buy_ticks.unwrap_or(0)
                );
                assert!(
                    p.max_shop_buy_dist <= 3.5,
                    "{} shop dist {}",
                    p.name,
                    p.max_shop_buy_dist
                );
                assert!(
                    left_shop_floor[i],
                    "{} bought then never left the shop at floor level (end {:.1},{:.1},{:.1} max_y {:.1})",
                    p.name, p.x, p.y, p.z, max_y_island[i]
                );
            }
            assert!(
                p.iron_spent + u32::from(p.inv.iron) + p.iron_lost <= p.iron_picked,
                "{} iron ledger spent={} have={} lost={} picked={}",
                p.name,
                p.iron_spent,
                p.inv.iron,
                p.iron_lost,
                p.iron_picked
            );
            assert!(
                p.blocks_placed <= p.blocks_bought,
                "{} placed {} bought {}",
                p.name,
                p.blocks_placed,
                p.blocks_bought
            );
            if max_corner[i] >= 80 {
                let mut diag = String::new();
                for (j, q) in m.players.iter().enumerate() {
                    let _ = write!(
                        diag,
                        "\n  {} {} ({:.1},{:.1},{:.1}) left_room={} exterior={} corner={}",
                        q.name,
                        q.team.name(),
                        q.x,
                        q.y,
                        q.z,
                        left_spawn_room[j],
                        reached_exterior[j],
                        max_corner[j]
                    );
                }
                panic!(
                    "{} stalled on a spawn-room corner/ledge for {} ticks at ({:.1},{:.1},{:.1}) y_spawn={}{diag}",
                    p.name,
                    max_corner[i],
                    p.x,
                    p.y,
                    p.z,
                    m.map.team(p.team).spawn.y
                );
            }
            let shop = m.map.team(p.team).shop;
            let forge = m.map.team(p.team).forge;
            let upgrades = m.map.team(p.team).upgrades;
            let dwelling = (p.x - shop.x).hypot(p.z - shop.z) < 6.5
                || (p.x - forge.x).hypot(p.z - forge.z) < 4.5
                || (p.x - upgrades.x).hypot(p.z - upgrades.z) < 6.5;
            if !dwelling {
                assert!(
                    left_spawn_room[i] || reached_exterior[i],
                    "{} never left the spawn room toward bed/bridge (end {:.1},{:.1},{:.1} team={} role={} shop_buys={} placed={} forge={} idle={})",
                    p.name,
                    p.x,
                    p.y,
                    p.z,
                    p.team.name(),
                    p.role.name(),
                    p.shop_buys,
                    p.blocks_placed,
                    p.visited_forge,
                    p.idle_ticks
                );
            }
        }
        for team in TeamColor::ALL {
            let any = m.players.iter().enumerate().any(|(i, p)| {
                p.team == team && p.bot && (left_spawn_room[i] || reached_exterior[i])
            });
            if !any {
                let mut diag = String::new();
                for (i, p) in m.players.iter().enumerate() {
                    if p.team != team {
                        continue;
                    }
                    let spawn = m.map.team(p.team).spawn;
                    let shop = m.map.team(p.team).shop;
                    let bed = m.map.team(p.team).bed;
                    let _ = write!(
                        diag,
                        "\n  {} {} ({:.1},{:.1},{:.1}) spawn_xz={:.1} shop_xz={:.1} bed_xz={:.1} left_room={} exterior={} buys={} placed={} forge={} idle={}",
                        p.name,
                        p.role.name(),
                        p.x,
                        p.y,
                        p.z,
                        (p.x - spawn.x).hypot(p.z - spawn.z),
                        (p.x - shop.x).hypot(p.z - shop.z),
                        (p.x - bed.x).hypot(p.z - bed.z),
                        left_spawn_room[i],
                        reached_exterior[i],
                        p.shop_buys,
                        p.blocks_placed,
                        p.visited_forge,
                        p.idle_ticks
                    );
                }
                panic!("{team:?} had no bot leave the spawn room{diag}");
            }
        }
        assert!(
            shoppers >= 4,
            "each team should shop on real Eastwood, shoppers={shoppers}"
        );
        assert!(
            teams_defended >= 1 || bed_side_placed >= 4,
            "bots must place bed defense after leaving the shop, teams={teams_defended} bed_side={bed_side_placed} placed={}",
            m.arena.player_placed.len()
        );
        assert!(
            outward > 0,
            "bots must bridge off the island after shopping, outward={outward} placed={}",
            m.arena.player_placed.len()
        );
    }

    #[test]
    fn melee_and_void_kills_transfer_all_four_currencies() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let blue = first_of(&m, TeamColor::Blue);
        m.players[red].bot = false;
        m.players[blue].bot = false;
        m.players[red].inv.iron = 0;
        m.players[red].inv.gold = 0;
        m.players[red].inv.diamond = 0;
        m.players[red].inv.emerald = 0;
        m.players[blue].inv.iron = 8;
        m.players[blue].inv.gold = 3;
        m.players[blue].inv.diamond = 2;
        m.players[blue].inv.emerald = 1;
        m.players[blue].health = 1.0;
        let spawn = m.map.team(TeamColor::Red).spawn;
        m.players[red].set_pos(spawn.x, spawn.y, spawn.z);
        m.players[blue].set_pos(spawn.x + 1.0, spawn.y, spawn.z);
        m.players[red].attack_cooldown = 0;
        m.melee(red, blue);
        assert!(
            !m.players[blue].is_alive() || m.players[blue].health < 1.0,
            "melee should connect"
        );
        if m.players[blue].is_alive() {
            m.kill(blue, Some(red), "melee");
        }
        assert_eq!(m.players[red].inv.iron, 8);
        assert_eq!(m.players[red].inv.gold, 3);
        assert_eq!(m.players[red].inv.diamond, 2);
        assert_eq!(m.players[red].inv.emerald, 1);
        assert_eq!(m.players[red].iron_picked, 8);
        assert_eq!(m.players[blue].inv.iron, 0);

        let green = first_of(&m, TeamColor::Green);
        m.players[green].bot = false;
        m.players[green].inv.iron = 5;
        m.players[green].inv.gold = 1;
        m.players[green].inv.diamond = 4;
        m.players[green].inv.emerald = 2;
        m.players[red].attack_cooldown = 0;
        m.players[green].set_pos(spawn.x + 1.2, spawn.y, spawn.z);
        m.melee(red, green);
        assert_eq!(m.players[green].last_attacker, Some(red));
        m.players[green].y = f64::from(m.arena.void_y) - 2.0;
        m.tick_once();
        assert!(m.players[green].void_deaths >= 1);
        assert_eq!(m.players[red].inv.iron, 13);
        assert_eq!(m.players[red].inv.gold, 4);
        assert_eq!(m.players[red].inv.diamond, 6);
        assert_eq!(m.players[red].inv.emerald, 3);
        assert_eq!(m.players[green].inv.emerald, 0);
    }

    #[test]
    fn combat_tag_expires_after_ten_seconds() {
        let mut m = started();
        let red = first_of(&m, TeamColor::Red);
        let blue = first_of(&m, TeamColor::Blue);
        m.players[red].bot = false;
        m.players[blue].bot = false;
        let spawn = m.map.team(TeamColor::Red).spawn;
        m.players[red].set_pos(spawn.x, spawn.y, spawn.z);
        m.players[blue].set_pos(spawn.x + 1.0, spawn.y, spawn.z);
        m.players[red].attack_cooldown = 0;
        m.melee(red, blue);
        m.players[blue].inv.iron = 7;
        m.tick = COMBAT_LOG_TICKS + 1;
        m.players[blue].last_hit_tick = 0;
        m.players[blue].y = f64::from(m.arena.void_y) - 2.0;
        m.tick_once();
        assert!(m.players[blue].void_deaths >= 1);
        assert_eq!(m.players[red].kills, 0);
        assert_eq!(m.players[red].inv.iron, 0);
        assert_eq!(m.players[blue].inv.iron, 0);
    }
}
