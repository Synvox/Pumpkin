//! Team upgrades NPC: sharpness, protection, miner, forge, heal pool, dragon, traps.

use crate::catalog::{Currency, Price};
use crate::inventory::BwInventory;
use crate::traps::{TrapKind, TrapQueue};

/// Forge upgrade purchased with diamonds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ForgeTier {
    None,
    Iron,
    Golden,
    Emerald,
    Molten,
}

impl ForgeTier {
    pub const IRON_PRICE: Price = Price::diamond(4);
    pub const GOLDEN_PRICE: Price = Price::diamond(8);
    pub const EMERALD_PRICE: Price = Price::diamond(12);
    pub const MOLTEN_PRICE: Price = Price::diamond(16);

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::None => "Forge",
            Self::Iron => "Iron Forge",
            Self::Golden => "Golden Forge",
            Self::Emerald => "Emerald Forge",
            Self::Molten => "Molten Forge",
        }
    }

    /// Iron & gold spawn multiplier versus the unupgraded forge.
    #[must_use]
    pub const fn resource_multiplier(self) -> f32 {
        match self {
            Self::None => 1.0,
            Self::Iron => 1.5,
            Self::Golden => 2.0,
            Self::Emerald => 2.0,
            Self::Molten => 3.0,
        }
    }

    #[must_use]
    pub const fn drops_emerald(self) -> bool {
        matches!(self, Self::Emerald | Self::Molten)
    }

    #[must_use]
    pub const fn emerald_interval_ticks(self) -> u32 {
        match self {
            Self::Molten => 200,
            Self::Emerald => 300,
            Self::None | Self::Iron | Self::Golden => u32::MAX,
        }
    }

    #[must_use]
    pub const fn next(self) -> Option<(Self, Price)> {
        match self {
            Self::None => Some((Self::Iron, Self::IRON_PRICE)),
            Self::Iron => Some((Self::Golden, Self::GOLDEN_PRICE)),
            Self::Golden => Some((Self::Emerald, Self::EMERALD_PRICE)),
            Self::Emerald => Some((Self::Molten, Self::MOLTEN_PRICE)),
            Self::Molten => None,
        }
    }
}

/// Per-team upgrade state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamUpgrades {
    pub sharpness: bool,
    pub protection: u8,
    pub maniac_miner: u8,
    pub forge: ForgeTier,
    pub heal_pool: bool,
    pub dragon_buff: bool,
    pub traps: TrapQueue,
}

impl Default for TeamUpgrades {
    fn default() -> Self {
        Self {
            sharpness: false,
            protection: 0,
            maniac_miner: 0,
            forge: ForgeTier::None,
            heal_pool: false,
            dragon_buff: false,
            traps: TrapQueue::default(),
        }
    }
}

impl TeamUpgrades {
    pub const SHARPNESS_PRICE: Price = Price::diamond(8);
    pub const PROTECTION: [Price; 4] = [
        Price::diamond(5),
        Price::diamond(10),
        Price::diamond(20),
        Price::diamond(30),
    ];
    pub const MANIAC: [Price; 2] = [Price::diamond(4), Price::diamond(6)];
    pub const HEAL_POOL_PRICE: Price = Price::diamond(3);
    pub const DRAGON_BUFF_PRICE: Price = Price::diamond(5);

    #[must_use]
    pub fn protection_price(&self) -> Option<Price> {
        Self::PROTECTION.get(self.protection as usize).copied()
    }

    #[must_use]
    pub fn maniac_price(&self) -> Option<Price> {
        Self::MANIAC.get(self.maniac_miner as usize).copied()
    }

    pub fn buy_sharpness(&mut self, inv: &mut BwInventory) -> UpgradeBuy {
        if self.sharpness {
            return UpgradeBuy::AlreadyMax;
        }
        pay(inv, Self::SHARPNESS_PRICE, || self.sharpness = true)
    }

    pub fn buy_protection(&mut self, inv: &mut BwInventory) -> UpgradeBuy {
        let Some(price) = self.protection_price() else {
            return UpgradeBuy::AlreadyMax;
        };
        pay(inv, price, || self.protection += 1)
    }

    pub fn buy_maniac(&mut self, inv: &mut BwInventory) -> UpgradeBuy {
        let Some(price) = self.maniac_price() else {
            return UpgradeBuy::AlreadyMax;
        };
        pay(inv, price, || self.maniac_miner += 1)
    }

    pub fn buy_forge(&mut self, inv: &mut BwInventory) -> UpgradeBuy {
        let Some((next, price)) = self.forge.next() else {
            return UpgradeBuy::AlreadyMax;
        };
        pay(inv, price, || self.forge = next)
    }

    pub fn buy_heal_pool(&mut self, inv: &mut BwInventory) -> UpgradeBuy {
        if self.heal_pool {
            return UpgradeBuy::AlreadyMax;
        }
        pay(inv, Self::HEAL_POOL_PRICE, || self.heal_pool = true)
    }

    pub fn buy_dragon_buff(&mut self, inv: &mut BwInventory) -> UpgradeBuy {
        if self.dragon_buff {
            return UpgradeBuy::AlreadyMax;
        }
        pay(inv, Self::DRAGON_BUFF_PRICE, || self.dragon_buff = true)
    }

    pub fn buy_trap(&mut self, inv: &mut BwInventory, kind: TrapKind) -> UpgradeBuy {
        let Some(price) = self.traps.next_price() else {
            return UpgradeBuy::AlreadyMax;
        };
        if !inv.try_pay(price) {
            return UpgradeBuy::CannotAfford {
                price,
                have: inv.currency(Currency::Diamond),
            };
        }
        if self.traps.push(kind) {
            UpgradeBuy::Bought
        } else {
            inv.add_currency(Currency::Diamond, price.amount);
            UpgradeBuy::AlreadyMax
        }
    }
}

/// Outcome of a team-upgrade purchase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpgradeBuy {
    Bought,
    AlreadyMax,
    CannotAfford { price: Price, have: u16 },
}

#[must_use]
pub const fn upgrade_message(result: UpgradeBuy) -> &'static str {
    match result {
        UpgradeBuy::Bought => "Upgrade purchased",
        UpgradeBuy::AlreadyMax => "Already maxed",
        UpgradeBuy::CannotAfford { .. } => "Not enough diamonds",
    }
}

fn pay(inv: &mut BwInventory, price: Price, apply: impl FnOnce()) -> UpgradeBuy {
    let have = inv.currency(price.currency);
    if !inv.try_pay(price) {
        return UpgradeBuy::CannotAfford { price, have };
    }
    apply();
    UpgradeBuy::Bought
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forge_costs_and_multipliers() {
        assert_eq!(ForgeTier::None.resource_multiplier(), 1.0);
        assert_eq!(ForgeTier::Iron.resource_multiplier(), 1.5);
        assert_eq!(ForgeTier::Golden.resource_multiplier(), 2.0);
        assert_eq!(ForgeTier::Molten.resource_multiplier(), 3.0);
        assert!(ForgeTier::Emerald.drops_emerald());
        assert!(!ForgeTier::Golden.drops_emerald());
        assert_eq!(
            ForgeTier::None.next(),
            Some((ForgeTier::Iron, Price::diamond(4)))
        );
        assert_eq!(
            ForgeTier::Emerald.next(),
            Some((ForgeTier::Molten, Price::diamond(16)))
        );
    }

    #[test]
    fn protection_ladder() {
        let mut up = TeamUpgrades::default();
        let mut inv = BwInventory::starter();
        inv.diamond = 5;
        assert_eq!(up.buy_protection(&mut inv), UpgradeBuy::Bought);
        assert_eq!(up.protection, 1);
        assert_eq!(inv.diamond, 0);
        inv.diamond = 10;
        assert_eq!(up.buy_protection(&mut inv), UpgradeBuy::Bought);
        assert_eq!(up.protection, 2);
        inv.diamond = 20;
        assert_eq!(up.buy_protection(&mut inv), UpgradeBuy::Bought);
        inv.diamond = 30;
        assert_eq!(up.buy_protection(&mut inv), UpgradeBuy::Bought);
        assert_eq!(up.protection, 4);
        assert_eq!(up.buy_protection(&mut inv), UpgradeBuy::AlreadyMax);
    }

    #[test]
    fn sharpness_eight_diamonds() {
        let mut up = TeamUpgrades::default();
        let mut inv = BwInventory::starter();
        inv.diamond = 8;
        assert_eq!(up.buy_sharpness(&mut inv), UpgradeBuy::Bought);
        assert!(up.sharpness);
        assert_eq!(inv.diamond, 0);
        assert_eq!(up.buy_sharpness(&mut inv), UpgradeBuy::AlreadyMax);
    }
}
