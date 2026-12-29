//! Combatant state shared by humans and bots.

use uuid::Uuid;

use crate::catalog::{Currency, ShopItem};
use crate::config::BotDifficulty;
use crate::inventory::{BwInventory, ResourcePile};
use crate::team::TeamColor;

pub const RESPAWN_TICKS: u32 = 5 * 20;
pub const MAX_HEALTH: f32 = 20.0;
pub const MAGIC_MILK_TICKS: u32 = 30 * 20;
pub const INVIS_TICKS: u32 = 30 * 20;

/// Stand this close to the Item Shop villager before shopping.
pub const SHOP_STAND_RANGE: f64 = 3.0;
/// Buy gate: a little looser than stand range so a last-tick step still counts.
pub const SHOP_BUY_RANGE: f64 = 3.5;
/// Minimum ticks spent at the Item Shop facing the villager before the first buy.
pub const SHOP_MIN_TICKS: u32 = 50;
pub const SHOP_MAX_TICKS: u32 = 90;
pub const SHOP_BUY_CADENCE: u32 = 8;
/// Team Upgrades villager linger before a diamond purchase.
pub const UPGRADE_STAND_RANGE: f64 = 3.0;
pub const UPGRADE_BUY_RANGE: f64 = 3.5;
pub const UPGRADE_MIN_TICKS: u32 = 40;
pub const UPGRADE_MAX_TICKS: u32 = 60;
/// Combat-tag window for void knock-offs (~10 seconds).
pub const COMBAT_LOG_TICKS: u64 = 200;

/// Per-team bot archetype (4 bots = Builder, Bridger, Attacker, Gatherer).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BotRole {
    Builder,
    Bridger,
    Attacker,
    Gatherer,
}

impl BotRole {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Builder => "Builder",
            Self::Bridger => "Bridger",
            Self::Attacker => "Attacker",
            Self::Gatherer => "Gatherer",
        }
    }

    #[must_use]
    pub const fn for_slot(slot: usize) -> Self {
        match slot % 4 {
            0 => Self::Bridger,
            1 => Self::Builder,
            2 => Self::Gatherer,
            _ => Self::Attacker,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PlayerId(pub Uuid);

impl PlayerId {
    #[must_use]
    pub fn new() -> Self {
        Self(Uuid::new_v4())
    }

    #[must_use]
    pub fn from_name(name: &str) -> Self {
        Self(Uuid::new_v3(&Uuid::NAMESPACE_DNS, name.as_bytes()))
    }
}

impl Default for PlayerId {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LifeState {
    Alive,
    Respawning { ticks: u32 },
    Eliminated,
}

#[derive(Debug, Clone)]
pub struct Combatant {
    pub id: PlayerId,
    pub name: String,
    pub team: TeamColor,
    pub bot: bool,
    pub role: BotRole,
    pub home_role: BotRole,
    pub idle_ticks: u32,
    pub difficulty: BotDifficulty,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub vx: f64,
    pub vy: f64,
    pub vz: f64,
    pub yaw: f32,
    pub pitch: f32,
    pub sneaking: bool,
    pub swinging: bool,
    pub health: f32,
    pub inv: BwInventory,
    pub life: LifeState,
    pub kills: u32,
    pub final_kills: u32,
    pub beds: u32,
    pub deaths: u32,
    pub void_deaths: u32,
    pub shop_buys: u32,
    pub blocks_placed: u32,
    pub magic_milk: u32,
    pub invis: u32,
    pub speed: u32,
    pub jump: u32,
    pub blindness: u32,
    pub mining_fatigue: u32,
    pub attack_cooldown: u32,
    pub last_attacker: Option<usize>,
    pub last_hit_tick: u64,
    pub spawn_x: f64,
    pub spawn_y: f64,
    pub spawn_z: f64,
    pub on_ground: bool,
    pub mining: Option<((i32, i32, i32), u32)>,
    /// Local A* walk cells toward the current move dest.
    pub path_goal: Option<(i32, i32, i32)>,
    pub path_cells: Vec<(i32, i32, i32)>,
    pub path_i: usize,
    pub path_placed: usize,
    /// Entity id on the live server, if spawned.
    pub entity_id: Option<i32>,
    /// Set when the combatant snaps to island spawn so the live client is teleported once.
    pub pending_live_spawn: bool,
    /// Ticks standing at the Item Shop villager this visit.
    pub shop_ticks: u32,
    /// Ticks to skip a new Item Shop visit after one finishes.
    pub shop_cooldown: u32,
    /// Ticks standing at the Team Upgrades villager this visit.
    pub upgrade_ticks: u32,
    /// True once this life has stood in the team forge pit.
    pub visited_forge: bool,
    /// Shortest linger observed on a successful Item Shop buy this match.
    pub min_shop_buy_ticks: Option<u32>,
    /// Farthest distance from `team.shop` on a successful Item Shop buy.
    pub max_shop_buy_dist: f64,
    /// Successful Item Shop buys made before visiting the forge this life.
    pub shop_buys_without_forge: u32,
    pub upgrade_buys: u32,
    pub min_upgrade_buy_ticks: Option<u32>,
    pub max_upgrade_buy_dist: f64,
    pub iron_picked: u32,
    pub gold_picked: u32,
    pub diamond_picked: u32,
    pub emerald_picked: u32,
    pub iron_spent: u32,
    pub gold_spent: u32,
    pub diamond_spent: u32,
    pub emerald_spent: u32,
    pub iron_lost: u32,
    pub gold_lost: u32,
    pub diamond_lost: u32,
    pub emerald_lost: u32,
    pub blocks_bought: u32,
    pub pending_kill_loot: ResourcePile,
}

impl Combatant {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        team: TeamColor,
        bot: bool,
        role: BotRole,
        difficulty: BotDifficulty,
        spawn: (f64, f64, f64),
    ) -> Self {
        let name = name.into();
        let id = PlayerId::from_name(&name);
        Self {
            id,
            name,
            team,
            bot,
            role,
            home_role: role,
            idle_ticks: 0,
            difficulty,
            x: spawn.0,
            y: spawn.1,
            z: spawn.2,
            vx: 0.0,
            vy: 0.0,
            vz: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            sneaking: false,
            swinging: false,
            health: MAX_HEALTH,
            inv: BwInventory::starter(),
            life: LifeState::Alive,
            kills: 0,
            final_kills: 0,
            beds: 0,
            deaths: 0,
            void_deaths: 0,
            shop_buys: 0,
            blocks_placed: 0,
            magic_milk: 0,
            invis: 0,
            speed: 0,
            jump: 0,
            blindness: 0,
            mining_fatigue: 0,
            attack_cooldown: 0,
            last_attacker: None,
            last_hit_tick: 0,
            spawn_x: spawn.0,
            spawn_y: spawn.1,
            spawn_z: spawn.2,
            on_ground: true,
            mining: None,
            path_goal: None,
            path_cells: Vec::new(),
            path_i: 0,
            path_placed: 0,
            entity_id: None,
            pending_live_spawn: false,
            shop_ticks: 0,
            shop_cooldown: 0,
            upgrade_ticks: 0,
            visited_forge: false,
            min_shop_buy_ticks: None,
            max_shop_buy_dist: 0.0,
            shop_buys_without_forge: 0,
            upgrade_buys: 0,
            min_upgrade_buy_ticks: None,
            max_upgrade_buy_dist: 0.0,
            iron_picked: 0,
            gold_picked: 0,
            diamond_picked: 0,
            emerald_picked: 0,
            iron_spent: 0,
            gold_spent: 0,
            diamond_spent: 0,
            emerald_spent: 0,
            iron_lost: 0,
            gold_lost: 0,
            diamond_lost: 0,
            emerald_lost: 0,
            blocks_bought: 0,
            pending_kill_loot: ResourcePile::default(),
        }
    }

    #[must_use]
    pub fn is_alive(&self) -> bool {
        matches!(self.life, LifeState::Alive)
    }

    #[must_use]
    pub fn is_eliminated(&self) -> bool {
        matches!(self.life, LifeState::Eliminated)
    }

    pub fn tick_effects(&mut self) {
        self.magic_milk = self.magic_milk.saturating_sub(1);
        self.invis = self.invis.saturating_sub(1);
        self.speed = self.speed.saturating_sub(1);
        self.jump = self.jump.saturating_sub(1);
        self.blindness = self.blindness.saturating_sub(1);
        self.mining_fatigue = self.mining_fatigue.saturating_sub(1);
        self.attack_cooldown = self.attack_cooldown.saturating_sub(1);
        self.swinging = false;
        if let LifeState::Respawning { ticks } = self.life {
            if ticks <= 1 {
                self.life = LifeState::Alive;
                self.health = MAX_HEALTH;
                self.x = self.spawn_x;
                self.y = self.spawn_y;
                self.z = self.spawn_z;
                self.vx = 0.0;
                self.vy = 0.0;
                self.vz = 0.0;
                self.on_ground = true;
                self.mining = None;
                self.path_goal = None;
                self.path_cells.clear();
                self.path_i = 0;
                self.path_placed = 0;
                self.pending_live_spawn = true;
                self.shop_ticks = 0;
                self.shop_cooldown = 0;
                self.upgrade_ticks = 0;
                self.visited_forge = false;
                self.idle_ticks = 0;
            } else {
                self.life = LifeState::Respawning { ticks: ticks - 1 };
            }
        }
    }

    pub fn drink(&mut self, item: ShopItem) -> bool {
        match item {
            ShopItem::SpeedPotion if self.inv.speed_potion > 0 => {
                self.inv.speed_potion -= 1;
                self.speed = 45 * 20;
                true
            }
            ShopItem::JumpPotion if self.inv.jump_potion > 0 => {
                self.inv.jump_potion -= 1;
                self.jump = 45 * 20;
                true
            }
            ShopItem::InvisPotion if self.inv.invis_potion > 0 => {
                self.inv.invis_potion -= 1;
                self.invis = INVIS_TICKS;
                true
            }
            ShopItem::MagicMilk if self.inv.magic_milk > 0 => {
                self.inv.magic_milk -= 1;
                self.magic_milk = MAGIC_MILK_TICKS;
                true
            }
            ShopItem::GoldenApple if self.inv.golden_apple > 0 => {
                self.inv.golden_apple -= 1;
                self.health = (self.health + 8.0).min(MAX_HEALTH);
                true
            }
            _ => false,
        }
    }

    pub fn die(&mut self, bed_alive: bool) -> bool {
        self.deaths += 1;
        self.inv.on_death();
        self.health = 0.0;
        self.vx = 0.0;
        self.vy = 0.0;
        self.vz = 0.0;
        self.invis = 0;
        self.last_attacker = None;
        if bed_alive {
            self.life = LifeState::Respawning {
                ticks: RESPAWN_TICKS,
            };
            false
        } else {
            self.life = LifeState::Eliminated;
            true
        }
    }

    #[must_use]
    pub fn pos(&self) -> (f64, f64, f64) {
        (self.x, self.y, self.z)
    }

    pub fn set_pos(&mut self, x: f64, y: f64, z: f64) {
        self.x = x;
        self.y = y;
        self.z = z;
    }

    /// Minecraft body/head yaw: 0 looks +Z, -90 looks +X.
    #[must_use]
    pub fn minecraft_yaw(dx: f64, dz: f64) -> f32 {
        (-dx).atan2(dz).to_degrees() as f32
    }

    pub fn look_at(&mut self, x: f64, y: f64, z: f64) {
        let dx = x - self.x;
        let dy = y - (self.y + 1.62);
        let dz = z - self.z;
        self.yaw = Self::minecraft_yaw(dx, dz);
        let dist = dx.hypot(dz).max(0.001);
        self.pitch = ((-dy).atan2(dist).to_degrees() as f32).clamp(-90.0, 90.0);
    }

    /// Face a horizontal direction at natural eye level (never straight up/down).
    pub fn face_walk(&mut self, dx: f64, dz: f64) {
        if dx.hypot(dz) < 0.01 {
            self.pitch = self.pitch.clamp(-20.0, 20.0);
            return;
        }
        self.yaw = Self::minecraft_yaw(dx, dz);
        self.pitch = self.pitch.clamp(-20.0, 20.0);
    }

    /// Hypixel shift-bridge: look back at the block just placed, pitch ~75° down.
    pub fn face_bridge_back(&mut self, travel_dx: f64, travel_dz: f64) {
        if travel_dx.hypot(travel_dz) < 0.01 {
            self.pitch = 75.0;
            return;
        }
        let walk = Self::minecraft_yaw(travel_dx, travel_dz);
        self.yaw = (walk + 180.0).rem_euclid(360.0);
        if self.yaw > 180.0 {
            self.yaw -= 360.0;
        }
        self.pitch = 75.0;
    }

    pub fn clamp_idle_pitch(&mut self) {
        self.pitch = self.pitch.clamp(-20.0, 20.0);
    }

    pub fn note_pickup(&mut self, currency: Currency, amount: u16) {
        match currency {
            Currency::Iron => self.iron_picked = self.iron_picked.saturating_add(u32::from(amount)),
            Currency::Gold => self.gold_picked = self.gold_picked.saturating_add(u32::from(amount)),
            Currency::Diamond => {
                self.diamond_picked = self.diamond_picked.saturating_add(u32::from(amount));
            }
            Currency::Emerald => {
                self.emerald_picked = self.emerald_picked.saturating_add(u32::from(amount));
            }
        }
    }

    pub fn note_spend(&mut self, currency: Currency, amount: u16) {
        match currency {
            Currency::Iron => self.iron_spent = self.iron_spent.saturating_add(u32::from(amount)),
            Currency::Gold => self.gold_spent = self.gold_spent.saturating_add(u32::from(amount)),
            Currency::Diamond => {
                self.diamond_spent = self.diamond_spent.saturating_add(u32::from(amount));
            }
            Currency::Emerald => {
                self.emerald_spent = self.emerald_spent.saturating_add(u32::from(amount));
            }
        }
    }

    pub fn note_loss(&mut self, pile: ResourcePile) {
        self.iron_lost = self.iron_lost.saturating_add(u32::from(pile.iron));
        self.gold_lost = self.gold_lost.saturating_add(u32::from(pile.gold));
        self.diamond_lost = self.diamond_lost.saturating_add(u32::from(pile.diamond));
        self.emerald_lost = self.emerald_lost.saturating_add(u32::from(pile.emerald));
    }

    pub fn note_loot(&mut self, pile: ResourcePile) {
        self.note_pickup(Currency::Iron, pile.iron);
        self.note_pickup(Currency::Gold, pile.gold);
        self.note_pickup(Currency::Diamond, pile.diamond);
        self.note_pickup(Currency::Emerald, pile.emerald);
        self.pending_kill_loot.iron = self.pending_kill_loot.iron.saturating_add(pile.iron);
        self.pending_kill_loot.gold = self.pending_kill_loot.gold.saturating_add(pile.gold);
        self.pending_kill_loot.diamond =
            self.pending_kill_loot.diamond.saturating_add(pile.diamond);
        self.pending_kill_loot.emerald =
            self.pending_kill_loot.emerald.saturating_add(pile.emerald);
    }

    pub fn take_kill_loot(&mut self) -> ResourcePile {
        let pile = self.pending_kill_loot;
        self.pending_kill_loot = ResourcePile::default();
        pile
    }

    #[must_use]
    pub fn distance_to(&self, other: &Self) -> f64 {
        let dx = self.x - other.x;
        let dy = self.y - other.y;
        let dz = self.z - other.z;
        dx.hypot(dz).hypot(dy)
    }

    #[must_use]
    pub fn distance_to_point(&self, x: f64, y: f64, z: f64) -> f64 {
        (self.x - x).hypot(self.z - z).hypot(self.y - y)
    }

    /// True while melee/fireball knockback should override bot pathing.
    /// Falling is owned by gravity, not this flag, so Y never fights itself.
    #[must_use]
    pub fn riding_knockback(&self) -> bool {
        self.vx.hypot(self.vz) > 0.20
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn respawn_then_final_kill() {
        let mut p = Combatant::new(
            "Bot",
            TeamColor::Red,
            true,
            BotRole::Bridger,
            BotDifficulty::Normal,
            (0.0, 70.0, 0.0),
        );
        assert!(!p.die(true));
        for _ in 0..RESPAWN_TICKS {
            p.tick_effects();
        }
        assert!(p.is_alive());
        assert_eq!(p.health, MAX_HEALTH);
        assert!(p.die(false));
        assert!(p.is_eliminated());
    }

    #[test]
    fn look_at_uses_minecraft_yaw() {
        let mut p = Combatant::new(
            "Bot",
            TeamColor::Red,
            true,
            BotRole::Bridger,
            BotDifficulty::Normal,
            (0.0, 70.0, 0.0),
        );
        p.look_at(0.0, 70.0, 4.0);
        assert!(
            p.yaw.abs() < 2.0,
            "looking +Z should be yaw 0, got {}",
            p.yaw
        );
        p.look_at(4.0, 70.0, 0.0);
        assert!(
            (p.yaw + 90.0).abs() < 2.0,
            "looking +X should be yaw -90, got {}",
            p.yaw
        );
        assert!(
            p.pitch.abs() < 25.0,
            "same-height look should be eye-level, pitch {}",
            p.pitch
        );
    }

    #[test]
    fn knockback_velocity_counts_as_riding() {
        let mut p = Combatant::new(
            "Bot",
            TeamColor::Red,
            true,
            BotRole::Bridger,
            BotDifficulty::Normal,
            (0.0, 70.0, 0.0),
        );
        assert!(!p.riding_knockback());
        p.vx = 0.5;
        assert!(p.riding_knockback());
        p.vx = 0.0;
        p.vy = -0.5;
        assert!(
            !p.riding_knockback(),
            "vertical fall is gravity, not knockback"
        );
    }
}
