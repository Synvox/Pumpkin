//! Hypixel item shop and team upgrades as `Generic9x6` chest GUIs.

use std::sync::{Arc, Mutex};

use pumpkin_core::entity::player::Player;
use pumpkin_core::plugin::gui::{PluginInventory, PluginScreenHandler};
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::screen::WindowType;
use pumpkin_inventory::Inventory;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;

use crate::catalog::{ShopCategory, ShopItem};
use crate::game::UpgradeKind;
use crate::traps::TrapKind;
use crate::upgrades::ForgeTier;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenGui {
    Shop(ShopCategory),
    Upgrades,
}

const CAT_SLOTS: [(usize, ShopCategory); 8] = [
    (0, ShopCategory::QuickBuy),
    (1, ShopCategory::Blocks),
    (2, ShopCategory::Melee),
    (3, ShopCategory::Armor),
    (4, ShopCategory::Tools),
    (5, ShopCategory::Ranged),
    (6, ShopCategory::Potions),
    (7, ShopCategory::Utility),
];

pub fn open_shop(player: &Player, category: ShopCategory) {
    let inv = Arc::new(PluginInventory::new(54));
    fill_shop(&inv, category);
    present(player, inv, "Item Shop");
}

pub fn open_upgrades(player: &Player) {
    let inv = Arc::new(PluginInventory::new(54));
    fill_upgrades(&inv);
    present(player, inv, "Team Upgrades");
}

fn present(player: &Player, inventory: Arc<PluginInventory>, title: &str) {
    player.increment_screen_handler_sync_id();
    let sync_id = player
        .screen_handler_sync_id
        .load(std::sync::atomic::Ordering::Relaxed);
    let handler: Arc<Mutex<dyn pumpkin_inventory::screen_handler::ScreenHandler>> =
        Arc::new(Mutex::new(PluginScreenHandler::new(
            sync_id,
            WindowType::Generic9x6,
            player.inventory(),
            &inventory,
            false,
            false,
        )));
    player.open_handled_screen_direct(
        handler,
        &TextComponent::text(title.to_string()).color_named(NamedColor::Gold),
    );
}

fn fill_shop(inv: &PluginInventory, category: ShopCategory) {
    for (slot, cat) in CAT_SLOTS {
        inv.set_stack(slot, ItemStack::new(1, category_item(cat)));
    }
    let items = items_for(category);
    for (i, item) in items.iter().enumerate() {
        let slot = 9 + i;
        if slot >= 54 {
            break;
        }
        inv.set_stack(slot, ItemStack::new(item.amount(), item.display_item()));
    }
}

fn fill_upgrades(inv: &PluginInventory) {
    let entries: [(&'static Item, u8); 10] = [
        (&Item::IRON_SWORD, 1),
        (&Item::IRON_CHESTPLATE, 1),
        (&Item::GOLDEN_PICKAXE, 1),
        (&Item::FURNACE, 1),
        (&Item::BEACON, 1),
        (&Item::DRAGON_EGG, 1),
        (&Item::TRIPWIRE_HOOK, 1),
        (&Item::TRIPWIRE_HOOK, 2),
        (&Item::TRIPWIRE_HOOK, 3),
        (&Item::TRIPWIRE_HOOK, 4),
    ];
    for (i, (item, count)) in entries.iter().enumerate() {
        inv.set_stack(9 + i, ItemStack::new(*count, *item));
    }
}

const fn category_item(cat: ShopCategory) -> &'static Item {
    match cat {
        ShopCategory::QuickBuy => &Item::NETHER_STAR,
        ShopCategory::Blocks => &Item::WHITE_WOOL,
        ShopCategory::Melee => &Item::STONE_SWORD,
        ShopCategory::Armor => &Item::CHAINMAIL_BOOTS,
        ShopCategory::Tools => &Item::WOODEN_PICKAXE,
        ShopCategory::Ranged => &Item::BOW,
        ShopCategory::Potions => &Item::POTION,
        ShopCategory::Utility => &Item::TNT,
    }
}

fn items_for(category: ShopCategory) -> Vec<ShopItem> {
    match category {
        ShopCategory::QuickBuy => crate::catalog::default_quick_buy()
            .into_iter()
            .flatten()
            .collect(),
        other => ShopItem::ALL
            .into_iter()
            .filter(|i| i.category() == other)
            .collect(),
    }
}

#[must_use]
pub fn shop_click(category: ShopCategory, slot: i16) -> Option<ShopAction> {
    let slot = usize::try_from(slot).ok()?;
    if let Some((_, cat)) = CAT_SLOTS.iter().copied().find(|(s, _)| *s == slot) {
        return Some(ShopAction::OpenCategory(cat));
    }
    if slot < 9 {
        return None;
    }
    let items = items_for(category);
    items.get(slot - 9).copied().map(ShopAction::Buy)
}

#[must_use]
pub fn upgrade_click(slot: i16) -> Option<UpgradeKind> {
    match slot {
        9 => Some(UpgradeKind::Sharpness),
        10 => Some(UpgradeKind::Protection),
        11 => Some(UpgradeKind::ManiacMiner),
        12 => Some(UpgradeKind::Forge),
        13 => Some(UpgradeKind::HealPool),
        14 => Some(UpgradeKind::DragonBuff),
        15 => Some(UpgradeKind::Trap(TrapKind::ItsATrap)),
        16 => Some(UpgradeKind::Trap(TrapKind::CounterOffensive)),
        17 => Some(UpgradeKind::Trap(TrapKind::Alarm)),
        18 => Some(UpgradeKind::Trap(TrapKind::MinerFatigue)),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShopAction {
    OpenCategory(ShopCategory),
    Buy(ShopItem),
}

#[must_use]
pub const fn forge_label(tier: ForgeTier) -> &'static str {
    tier.name()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_buy_wool_is_first_item_slot() {
        match shop_click(ShopCategory::QuickBuy, 9) {
            Some(ShopAction::Buy(ShopItem::Wool)) => {}
            other => panic!("expected wool, got {other:?}"),
        }
    }

    #[test]
    fn category_row_switches() {
        assert_eq!(
            shop_click(ShopCategory::QuickBuy, 1),
            Some(ShopAction::OpenCategory(ShopCategory::Blocks))
        );
    }

    #[test]
    fn upgrade_slots() {
        assert_eq!(upgrade_click(9), Some(UpgradeKind::Sharpness));
        assert_eq!(
            upgrade_click(15),
            Some(UpgradeKind::Trap(TrapKind::ItsATrap))
        );
    }
}
