//! Item shop purchases with exact 4v4v4v4 prices.

use crate::catalog::{PickaxeTier, Price, ShopItem};
use crate::inventory::BwInventory;
use crate::team::TeamColor;

/// Result of attempting to buy from the item shop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuyResult {
    Bought,
    AlreadyOwned,
    CannotAfford { price: Price, have: u16 },
}

/// Purchase `item` using the combatant's real inventory.
pub fn buy(inv: &mut BwInventory, item: ShopItem, team: TeamColor) -> BuyResult {
    let price = match item {
        ShopItem::Pickaxe => inv
            .pickaxe
            .next()
            .buy_price()
            .unwrap_or_else(|| ShopItem::Pickaxe.price()),
        ShopItem::Axe => inv
            .axe
            .next()
            .buy_price()
            .unwrap_or_else(|| ShopItem::Axe.price()),
        other => other.price(),
    };

    if item == ShopItem::Pickaxe && inv.pickaxe == PickaxeTier::Diamond {
        return BuyResult::AlreadyOwned;
    }
    if item == ShopItem::Axe && inv.axe == crate::catalog::AxeTier::Diamond {
        return BuyResult::AlreadyOwned;
    }
    if item == ShopItem::Shears && inv.shears {
        return BuyResult::AlreadyOwned;
    }
    if let Some(tier) = item.armor_tier()
        && inv.armor >= tier
    {
        return BuyResult::AlreadyOwned;
    }

    let have = inv.currency(price.currency);
    if !inv.try_pay(price) {
        return BuyResult::CannotAfford { price, have };
    }
    inv.add_shop_item(item, team);
    BuyResult::Bought
}

#[must_use]
pub const fn buy_message(result: BuyResult) -> &'static str {
    match result {
        BuyResult::Bought => "Purchased",
        BuyResult::AlreadyOwned => "Already owned",
        BuyResult::CannotAfford { .. } => "Not enough resources",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::ArmorTier;
    use crate::catalog::Currency;

    #[test]
    fn wool_costs_four_iron() {
        let mut inv = BwInventory::starter();
        inv.iron = 8;
        assert_eq!(
            buy(&mut inv, ShopItem::Wool, TeamColor::Red),
            BuyResult::Bought
        );
        assert_eq!(inv.iron, 4);
        assert_eq!(inv.wool, 16);
    }

    #[test]
    fn cannot_afford_obsidian() {
        let mut inv = BwInventory::starter();
        inv.emerald = 3;
        match buy(&mut inv, ShopItem::Obsidian, TeamColor::Blue) {
            BuyResult::CannotAfford { price, have } => {
                assert_eq!(price.currency, Currency::Emerald);
                assert_eq!(price.amount, 4);
                assert_eq!(have, 3);
            }
            other => panic!("expected cannot afford, got {other:?}"),
        }
        assert_eq!(inv.emerald, 3);
    }

    #[test]
    fn armor_is_permanent_and_not_rebought() {
        let mut inv = BwInventory::starter();
        inv.iron = 60;
        assert_eq!(
            buy(&mut inv, ShopItem::ChainmailArmor, TeamColor::Green),
            BuyResult::Bought
        );
        assert_eq!(inv.armor, ArmorTier::Chainmail);
        assert_eq!(
            buy(&mut inv, ShopItem::ChainmailArmor, TeamColor::Green),
            BuyResult::AlreadyOwned
        );
        assert_eq!(inv.iron, 30);
    }

    #[test]
    fn pickaxe_uses_ladder_prices() {
        let mut inv = BwInventory::starter();
        inv.iron = 20;
        inv.gold = 10;
        assert_eq!(
            buy(&mut inv, ShopItem::Pickaxe, TeamColor::Yellow),
            BuyResult::Bought
        );
        assert_eq!(inv.pickaxe, PickaxeTier::Wood);
        assert_eq!(inv.iron, 10);
        assert_eq!(
            buy(&mut inv, ShopItem::Pickaxe, TeamColor::Yellow),
            BuyResult::Bought
        );
        assert_eq!(inv.pickaxe, PickaxeTier::Iron);
        assert_eq!(inv.iron, 0);
        assert_eq!(
            buy(&mut inv, ShopItem::Pickaxe, TeamColor::Yellow),
            BuyResult::Bought
        );
        assert_eq!(inv.pickaxe, PickaxeTier::Gold);
        assert_eq!(inv.gold, 7);
    }
}
