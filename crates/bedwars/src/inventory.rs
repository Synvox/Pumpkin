//! Real inventories used by humans and bots alike.

use crate::catalog::{ArmorTier, AxeTier, Currency, PickaxeTier, Price, ShopItem};
use crate::team::TeamColor;

/// Iron, gold, diamonds, and emeralds moved in one steal or grant.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResourcePile {
    pub iron: u16,
    pub gold: u16,
    pub diamond: u16,
    pub emerald: u16,
}

impl ResourcePile {
    #[must_use]
    pub const fn from_inv(inv: &BwInventory) -> Self {
        Self {
            iron: inv.iron,
            gold: inv.gold,
            diamond: inv.diamond,
            emerald: inv.emerald,
        }
    }

    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.iron == 0 && self.gold == 0 && self.diamond == 0 && self.emerald == 0
    }
}

/// Stackable combatant inventory. Shared by bots and the match sim.
#[derive(Debug, Clone)]
pub struct BwInventory {
    pub iron: u16,
    pub gold: u16,
    pub diamond: u16,
    pub emerald: u16,
    pub wool: u16,
    pub terracotta: u16,
    pub glass: u16,
    pub end_stone: u16,
    pub ladder: u16,
    pub oak_planks: u16,
    pub obsidian: u16,
    pub stone_sword: u16,
    pub iron_sword: u16,
    pub diamond_sword: u16,
    pub knockback_stick: u16,
    pub arrows: u16,
    pub bow: u16,
    pub power_bow: u16,
    pub punch_bow: u16,
    pub speed_potion: u16,
    pub jump_potion: u16,
    pub invis_potion: u16,
    pub golden_apple: u16,
    pub bedbug: u16,
    pub dream_defender: u16,
    pub fireball: u16,
    pub tnt: u16,
    pub ender_pearl: u16,
    pub water_bucket: u16,
    pub bridge_egg: u16,
    pub magic_milk: u16,
    pub sponge: u16,
    pub popup_tower: u16,
    pub shears: bool,
    pub armor: ArmorTier,
    pub pickaxe: PickaxeTier,
    pub axe: AxeTier,
}

impl Default for BwInventory {
    fn default() -> Self {
        Self::starter()
    }
}

impl BwInventory {
    /// Wooden sword + leather armor. Hypixel starting kit.
    #[must_use]
    pub const fn starter() -> Self {
        Self {
            iron: 0,
            gold: 0,
            diamond: 0,
            emerald: 0,
            wool: 0,
            terracotta: 0,
            glass: 0,
            end_stone: 0,
            ladder: 0,
            oak_planks: 0,
            obsidian: 0,
            stone_sword: 0,
            iron_sword: 0,
            diamond_sword: 0,
            knockback_stick: 0,
            arrows: 0,
            bow: 0,
            power_bow: 0,
            punch_bow: 0,
            speed_potion: 0,
            jump_potion: 0,
            invis_potion: 0,
            golden_apple: 0,
            bedbug: 0,
            dream_defender: 0,
            fireball: 0,
            tnt: 0,
            ender_pearl: 0,
            water_bucket: 0,
            bridge_egg: 0,
            magic_milk: 0,
            sponge: 0,
            popup_tower: 0,
            shears: false,
            armor: ArmorTier::Leather,
            pickaxe: PickaxeTier::None,
            axe: AxeTier::None,
        }
    }

    #[must_use]
    pub const fn currency(&self, kind: Currency) -> u16 {
        match kind {
            Currency::Iron => self.iron,
            Currency::Gold => self.gold,
            Currency::Diamond => self.diamond,
            Currency::Emerald => self.emerald,
        }
    }

    pub fn add_currency(&mut self, kind: Currency, amount: u16) {
        match kind {
            Currency::Iron => self.iron = self.iron.saturating_add(amount),
            Currency::Gold => self.gold = self.gold.saturating_add(amount),
            Currency::Diamond => self.diamond = self.diamond.saturating_add(amount),
            Currency::Emerald => self.emerald = self.emerald.saturating_add(amount),
        }
    }

    pub fn try_pay(&mut self, price: Price) -> bool {
        let have = self.currency(price.currency);
        if have < price.amount {
            return false;
        }
        match price.currency {
            Currency::Iron => self.iron -= price.amount,
            Currency::Gold => self.gold -= price.amount,
            Currency::Diamond => self.diamond -= price.amount,
            Currency::Emerald => self.emerald -= price.amount,
        }
        true
    }

    /// Transfer iron/gold/diamond/emerald to the killer. Hypixel resource steal.
    pub fn steal_resources_into(&mut self, killer: &mut Self) -> ResourcePile {
        let pile = ResourcePile::from_inv(self);
        killer.iron = killer.iron.saturating_add(self.iron);
        killer.gold = killer.gold.saturating_add(self.gold);
        killer.diamond = killer.diamond.saturating_add(self.diamond);
        killer.emerald = killer.emerald.saturating_add(self.emerald);
        self.iron = 0;
        self.gold = 0;
        self.diamond = 0;
        self.emerald = 0;
        pile
    }

    pub fn add_shop_item(&mut self, item: ShopItem, team: TeamColor) {
        let _ = team;
        let n = u16::from(item.amount());
        match item {
            ShopItem::Wool => self.wool = self.wool.saturating_add(n),
            ShopItem::Terracotta => self.terracotta = self.terracotta.saturating_add(n),
            ShopItem::BlastProofGlass => self.glass = self.glass.saturating_add(n),
            ShopItem::EndStone => self.end_stone = self.end_stone.saturating_add(n),
            ShopItem::Ladder => self.ladder = self.ladder.saturating_add(n),
            ShopItem::OakPlanks => self.oak_planks = self.oak_planks.saturating_add(n),
            ShopItem::Obsidian => self.obsidian = self.obsidian.saturating_add(n),
            ShopItem::StoneSword => {
                self.stone_sword = 1;
                self.clear_weaker_swords();
            }
            ShopItem::IronSword => {
                self.iron_sword = 1;
                self.clear_weaker_swords();
            }
            ShopItem::DiamondSword => {
                self.diamond_sword = 1;
                self.clear_weaker_swords();
            }
            ShopItem::KnockbackStick => self.knockback_stick = 1,
            ShopItem::ChainmailArmor => {
                if self.armor < ArmorTier::Chainmail {
                    self.armor = ArmorTier::Chainmail;
                }
            }
            ShopItem::IronArmor => {
                if self.armor < ArmorTier::Iron {
                    self.armor = ArmorTier::Iron;
                }
            }
            ShopItem::DiamondArmor => self.armor = ArmorTier::Diamond,
            ShopItem::Shears => self.shears = true,
            ShopItem::Pickaxe => self.pickaxe = self.pickaxe.next(),
            ShopItem::Axe => self.axe = self.axe.next(),
            ShopItem::Arrow => self.arrows = self.arrows.saturating_add(n),
            ShopItem::Bow => self.bow = 1,
            ShopItem::PowerBow => self.power_bow = 1,
            ShopItem::PunchBow => self.punch_bow = 1,
            ShopItem::SpeedPotion => self.speed_potion = self.speed_potion.saturating_add(1),
            ShopItem::JumpPotion => self.jump_potion = self.jump_potion.saturating_add(1),
            ShopItem::InvisPotion => self.invis_potion = self.invis_potion.saturating_add(1),
            ShopItem::GoldenApple => self.golden_apple = self.golden_apple.saturating_add(1),
            ShopItem::Bedbug => self.bedbug = self.bedbug.saturating_add(1),
            ShopItem::DreamDefender => self.dream_defender = self.dream_defender.saturating_add(1),
            ShopItem::Fireball => self.fireball = self.fireball.saturating_add(1),
            ShopItem::Tnt => self.tnt = self.tnt.saturating_add(1),
            ShopItem::EnderPearl => self.ender_pearl = self.ender_pearl.saturating_add(1),
            ShopItem::WaterBucket => self.water_bucket = 1,
            ShopItem::BridgeEgg => self.bridge_egg = self.bridge_egg.saturating_add(1),
            ShopItem::MagicMilk => self.magic_milk = self.magic_milk.saturating_add(1),
            ShopItem::Sponge => self.sponge = self.sponge.saturating_add(n),
            ShopItem::PopupTower => self.popup_tower = self.popup_tower.saturating_add(1),
        }
    }

    fn clear_weaker_swords(&mut self) {
        if self.diamond_sword > 0 {
            self.iron_sword = 0;
            self.stone_sword = 0;
        } else if self.iron_sword > 0 {
            self.stone_sword = 0;
        }
    }

    /// Death: drop swords/blocks/utils, keep armor, shears, downgrade tools.
    pub fn on_death(&mut self) {
        self.iron = 0;
        self.gold = 0;
        self.diamond = 0;
        self.emerald = 0;
        self.wool = 0;
        self.terracotta = 0;
        self.glass = 0;
        self.end_stone = 0;
        self.ladder = 0;
        self.oak_planks = 0;
        self.obsidian = 0;
        self.stone_sword = 0;
        self.iron_sword = 0;
        self.diamond_sword = 0;
        self.knockback_stick = 0;
        self.arrows = 0;
        self.bow = 0;
        self.power_bow = 0;
        self.punch_bow = 0;
        self.speed_potion = 0;
        self.jump_potion = 0;
        self.invis_potion = 0;
        self.golden_apple = 0;
        self.bedbug = 0;
        self.dream_defender = 0;
        self.fireball = 0;
        self.tnt = 0;
        self.ender_pearl = 0;
        self.water_bucket = 0;
        self.bridge_egg = 0;
        self.magic_milk = 0;
        self.sponge = 0;
        self.popup_tower = 0;
        self.pickaxe = self.pickaxe.downgrade();
        self.axe = self.axe.downgrade();
    }

    #[must_use]
    pub const fn best_melee_damage(&self) -> f32 {
        if self.diamond_sword > 0 {
            7.0
        } else if self.iron_sword > 0 {
            6.0
        } else if self.stone_sword > 0 {
            5.0
        } else {
            4.0
        }
    }

    #[must_use]
    pub const fn has_blocks(&self) -> bool {
        self.wool > 0 || self.end_stone > 0 || self.oak_planks > 0 || self.terracotta > 0
    }

    pub fn consume_bridge_block(&mut self) -> bool {
        if self.wool > 0 {
            self.wool -= 1;
            true
        } else if self.oak_planks > 0 {
            self.oak_planks -= 1;
            true
        } else if self.terracotta > 0 {
            self.terracotta -= 1;
            true
        } else if self.end_stone > 0 {
            self.end_stone -= 1;
            true
        } else {
            false
        }
    }

    pub fn consume_defense_block(&mut self) -> Option<ShopItem> {
        if self.end_stone > 0 {
            self.end_stone -= 1;
            Some(ShopItem::EndStone)
        } else if self.oak_planks > 0 {
            self.oak_planks -= 1;
            Some(ShopItem::OakPlanks)
        } else if self.wool > 0 {
            self.wool -= 1;
            Some(ShopItem::Wool)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pay_and_steal() {
        let mut inv = BwInventory::starter();
        inv.iron = 20;
        assert!(inv.try_pay(Price::iron(10)));
        assert_eq!(inv.iron, 10);
        assert!(!inv.try_pay(Price::gold(1)));
        let mut killer = BwInventory::starter();
        let pile = inv.steal_resources_into(&mut killer);
        assert_eq!(pile.iron, 10);
        assert_eq!(killer.iron, 10);
        assert_eq!(inv.iron, 0);
    }

    #[test]
    fn armor_stays_tools_downgrade() {
        let mut inv = BwInventory::starter();
        inv.add_shop_item(ShopItem::DiamondArmor, TeamColor::Red);
        inv.add_shop_item(ShopItem::Shears, TeamColor::Red);
        inv.pickaxe = PickaxeTier::Diamond;
        inv.axe = AxeTier::Iron;
        inv.wool = 32;
        inv.on_death();
        assert_eq!(inv.armor, ArmorTier::Diamond);
        assert!(inv.shears);
        assert_eq!(inv.pickaxe, PickaxeTier::Gold);
        assert_eq!(inv.axe, AxeTier::Stone);
        assert_eq!(inv.wool, 0);
    }
}
