//! Hypixel item shop and team upgrades as `Generic9x6` chest GUIs.

use std::sync::{Arc, Mutex};

use pumpkin_core::entity::player::Player;
use pumpkin_core::plugin::gui::{PluginInventory, PluginScreenHandler};
use pumpkin_data::data_component_impl::{CustomNameImpl, EquipmentSlot};
use pumpkin_data::enchantment::Enchantment;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::screen::WindowType;
use pumpkin_data::sound::{Sound, SoundCategory};
use pumpkin_inventory::Inventory;
use pumpkin_inventory::player::player_inventory::PlayerInventory;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::play::CSetPlayerInventory;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;

use crate::catalog::{Currency, Price, ShopCategory, ShopItem};
use crate::game::UpgradeKind;
use crate::inventory::{BwInventory, ResourcePile};
use crate::team::TeamColor;
use crate::traps::TrapKind;
use crate::upgrades::{ForgeTier, TeamUpgrades};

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

/// Rows 2–4, 7 slots wide with empty left/right margins.
pub const CONTENT_SLOTS: [usize; 21] = [
    19, 20, 21, 22, 23, 24, 25, 28, 29, 30, 31, 32, 33, 34, 37, 38, 39, 40, 41, 42, 43,
];

const UPGRADE_SLOTS: [(usize, UpgradeKind); 10] = [
    (1, UpgradeKind::Sharpness),
    (2, UpgradeKind::Protection),
    (3, UpgradeKind::ManiacMiner),
    (4, UpgradeKind::Forge),
    (5, UpgradeKind::HealPool),
    (6, UpgradeKind::DragonBuff),
    (19, UpgradeKind::Trap(TrapKind::ItsATrap)),
    (20, UpgradeKind::Trap(TrapKind::CounterOffensive)),
    (21, UpgradeKind::Trap(TrapKind::Alarm)),
    (22, UpgradeKind::Trap(TrapKind::MinerFatigue)),
];

pub fn open_shop(
    player: &Player,
    inventory: &Arc<PluginInventory>,
    category: ShopCategory,
    team: TeamColor,
    purse: &BwInventory,
) {
    fill_shop(inventory, category, team, purse);
    present(player, inventory.clone(), "Item Shop");
}

pub fn open_upgrades(
    player: &Player,
    inventory: &Arc<PluginInventory>,
    upgrades: &TeamUpgrades,
    purse: &BwInventory,
) {
    fill_upgrades(inventory, upgrades, purse);
    present(player, inventory.clone(), "Team Upgrades");
}

/// Rewrite the already-open chest. Never sends `OpenScreen`.
pub fn refresh_shop(
    player: &Player,
    inventory: &PluginInventory,
    category: ShopCategory,
    team: TeamColor,
    purse: &BwInventory,
) {
    fill_shop(inventory, category, team, purse);
    send_contents(player);
}

pub fn refresh_upgrades(
    player: &Player,
    inventory: &PluginInventory,
    upgrades: &TeamUpgrades,
    purse: &BwInventory,
) {
    fill_upgrades(inventory, upgrades, purse);
    send_contents(player);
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

fn send_contents(player: &Player) {
    let handler = player
        .current_screen_handler
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clone();
    handler
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .send_content_updates();
}

pub fn fill_shop(
    inv: &PluginInventory,
    category: ShopCategory,
    team: TeamColor,
    purse: &BwInventory,
) {
    for slot in 0..54 {
        inv.set_stack(slot, ItemStack::EMPTY.clone());
    }
    for (slot, cat) in CAT_SLOTS {
        let mut stack = ItemStack::new(1, category_item(cat));
        style_name(
            &mut stack,
            cat.name(),
            if cat == category {
                NamedColor::Green
            } else {
                NamedColor::Gray
            },
        );
        stack.set_lore(vec![TextComponent::text(if cat == category {
            "Selected category"
        } else {
            "Click to view"
        })]);
        inv.set_stack(slot, stack);
    }
    for slot in 9..18 {
        let active = CAT_SLOTS
            .iter()
            .any(|(s, cat)| *s + 9 == slot && *cat == category);
        let pane = if active {
            &Item::LIME_STAINED_GLASS_PANE
        } else {
            &Item::GRAY_STAINED_GLASS_PANE
        };
        let mut stack = ItemStack::new(1, pane);
        style_name(&mut stack, " ", NamedColor::DarkGray);
        inv.set_stack(slot, stack);
    }
    for (i, item) in items_for(category).iter().enumerate() {
        let Some(&slot) = CONTENT_SLOTS.get(i) else {
            break;
        };
        inv.set_stack(slot, shop_icon(*item, team, purse));
    }
}

fn fill_upgrades(inv: &PluginInventory, upgrades: &TeamUpgrades, purse: &BwInventory) {
    for slot in 0..54 {
        inv.set_stack(slot, ItemStack::EMPTY.clone());
    }
    for (slot, kind) in UPGRADE_SLOTS {
        inv.set_stack(slot, upgrade_icon(kind, upgrades, purse));
    }
    for slot in 9..18 {
        let mut stack = ItemStack::new(1, &Item::GRAY_STAINED_GLASS_PANE);
        style_name(&mut stack, " ", NamedColor::DarkGray);
        inv.set_stack(slot, stack);
    }
}

fn shop_icon(item: ShopItem, team: TeamColor, purse: &BwInventory) -> ItemStack {
    let price = item.price();
    let can = purse.currency(price.currency) >= price.amount;
    let mut stack = ItemStack::new(item.amount(), item.display_item_for(team));
    style_name(
        &mut stack,
        item.name(),
        if can {
            NamedColor::Green
        } else {
            NamedColor::Red
        },
    );
    let cost = format!("Cost: {} {}", price.amount, price.currency.name());
    let hint = if can {
        "Click to purchase!".to_string()
    } else {
        format!("You don't have enough {}!", price.currency.name())
    };
    stack.set_lore(vec![
        TextComponent::text(cost).color_named(if can {
            NamedColor::Gray
        } else {
            NamedColor::Red
        }),
        TextComponent::text(item.name()),
        TextComponent::text(hint).color_named(if can {
            NamedColor::Yellow
        } else {
            NamedColor::Red
        }),
    ]);
    stack
}

fn upgrade_icon(kind: UpgradeKind, upgrades: &TeamUpgrades, purse: &BwInventory) -> ItemStack {
    let (item, name, price) = match kind {
        UpgradeKind::Sharpness => (
            &Item::IRON_SWORD,
            "Sharpened Swords",
            (!upgrades.sharpness).then_some(TeamUpgrades::SHARPNESS_PRICE),
        ),
        UpgradeKind::Protection => (
            &Item::IRON_CHESTPLATE,
            "Reinforced Armor",
            upgrades.protection_price(),
        ),
        UpgradeKind::ManiacMiner => (
            &Item::GOLDEN_PICKAXE,
            "Maniac Miner",
            upgrades.maniac_price(),
        ),
        UpgradeKind::Forge => {
            let (label, price) = match upgrades.forge.next() {
                Some((tier, price)) => (tier.name(), Some(price)),
                None => ("Molten Forge", None),
            };
            (&Item::FURNACE, label, price)
        }
        UpgradeKind::HealPool => (
            &Item::BEACON,
            "Heal Pool",
            (!upgrades.heal_pool).then_some(TeamUpgrades::HEAL_POOL_PRICE),
        ),
        UpgradeKind::DragonBuff => (
            &Item::DRAGON_EGG,
            "Dragon Buff",
            (!upgrades.dragon_buff).then_some(TeamUpgrades::DRAGON_BUFF_PRICE),
        ),
        UpgradeKind::Trap(_) => (
            &Item::TRIPWIRE_HOOK,
            "Buy a Trap",
            upgrades.traps.next_price(),
        ),
    };
    let can = price.is_none_or(|p| purse.currency(p.currency) >= p.amount);
    let mut stack = ItemStack::new(1, item);
    style_name(
        &mut stack,
        name,
        if price.is_none() {
            NamedColor::Aqua
        } else if can {
            NamedColor::Green
        } else {
            NamedColor::Red
        },
    );
    let mut lore = Vec::new();
    if let Some(price) = price {
        lore.push(
            TextComponent::text(format!("Cost: {} Diamonds", price.amount)).color_named(if can {
                NamedColor::Gray
            } else {
                NamedColor::Red
            }),
        );
        lore.push(TextComponent::text(if can {
            "Click to purchase!".to_string()
        } else {
            "You don't have enough Diamond!".to_string()
        }));
    } else {
        lore.push(TextComponent::text("Maxed").color_named(NamedColor::Aqua));
    }
    stack.set_lore(lore);
    stack
}

fn style_name(stack: &mut ItemStack, name: &str, color: NamedColor) {
    stack.set_data_component(CustomNameImpl {
        name: TextComponent::text(name.to_string()).color_named(color),
    });
}

const fn category_item(cat: ShopCategory) -> &'static Item {
    match cat {
        ShopCategory::QuickBuy => &Item::NETHER_STAR,
        ShopCategory::Blocks => &Item::TERRACOTTA,
        ShopCategory::Melee => &Item::GOLDEN_SWORD,
        ShopCategory::Armor => &Item::CHAINMAIL_BOOTS,
        ShopCategory::Tools => &Item::STONE_PICKAXE,
        ShopCategory::Ranged => &Item::BOW,
        ShopCategory::Potions => &Item::BREWING_STAND,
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
    let items = items_for(category);
    CONTENT_SLOTS
        .iter()
        .position(|&s| s == slot)
        .and_then(|i| items.get(i).copied())
        .map(ShopAction::Buy)
}

#[must_use]
pub fn upgrade_click(slot: i16) -> Option<UpgradeKind> {
    let slot = usize::try_from(slot).ok()?;
    UPGRADE_SLOTS
        .iter()
        .copied()
        .find(|(s, _)| *s == slot)
        .map(|(_, kind)| kind)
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

pub fn sync_currencies_from_live(player: &Player, inv: &mut BwInventory) {
    inv.iron = count_item(player, &Item::IRON_INGOT);
    inv.gold = count_item(player, &Item::GOLD_INGOT);
    inv.diamond = count_item(player, &Item::DIAMOND);
    inv.emerald = count_item(player, &Item::EMERALD);
}

pub fn apply_purchase(player: &Player, item: ShopItem, team: TeamColor, price: Price) {
    take_currency(player, price);
    grant_item(player, item, team);
    play_feedback(player, true);
}

/// After a sim buy, pull live ingots/gems down to match the combatant purse.
pub fn push_currencies_to_live(player: &Player, inv: &BwInventory) {
    let targets = [
        (&Item::IRON_INGOT, inv.iron),
        (&Item::GOLD_INGOT, inv.gold),
        (&Item::DIAMOND, inv.diamond),
        (&Item::EMERALD, inv.emerald),
    ];
    for (item, want) in targets {
        let have = count_item(player, item);
        if have > want {
            take_item(player, item, have - want);
        }
    }
}

pub fn play_feedback(player: &Player, bought: bool) {
    let sound = if bought {
        Sound::EntityExperienceOrbPickup
    } else {
        Sound::EntityVillagerNo
    };
    let pos = player.living_entity.entity.pos.load();
    player.world().play_sound(
        sound,
        SoundCategory::Players,
        &Vector3::new(pos.x, pos.y, pos.z),
    );
}

fn count_item(player: &Player, item: &'static Item) -> u16 {
    player.inventory.count_item(item).min(u32::from(u16::MAX)) as u16
}

fn take_currency(player: &Player, price: Price) {
    let item = match price.currency {
        Currency::Iron => &Item::IRON_INGOT,
        Currency::Gold => &Item::GOLD_INGOT,
        Currency::Diamond => &Item::DIAMOND,
        Currency::Emerald => &Item::EMERALD,
    };
    take_item(player, item, price.amount);
}

fn take_item(player: &Player, item: &'static Item, mut left: u16) {
    for slot in 0..PlayerInventory::MAIN_SIZE {
        if left == 0 {
            break;
        }
        let mut stack = player.inventory.get_stack(slot);
        if stack.is_empty() || stack.item.id != item.id {
            continue;
        }
        let take = u16::from(stack.item_count).min(left);
        stack.set_count(stack.item_count.saturating_sub(take as u8));
        left -= take;
        if stack.item_count == 0 {
            stack = ItemStack::EMPTY.clone();
        }
        player.inventory.set_stack(slot, stack.clone());
        player.try_send_slot_set_packet(&CSetPlayerInventory::new(
            VarInt(slot as i32),
            &stack.into(),
        ));
    }
}

pub fn grant_purchased(player: &Player, item: ShopItem, team: TeamColor) {
    grant_item(player, item, team);
}

/// Hypixel kill loot: insert the stolen ingots/gems and print `+12 Iron` lines.
pub fn grant_kill_loot(player: &Player, pile: ResourcePile) {
    let lines = [
        (pile.iron, &Item::IRON_INGOT, "Iron", NamedColor::Gray),
        (pile.gold, &Item::GOLD_INGOT, "Gold", NamedColor::Gold),
        (
            pile.diamond,
            &Item::DIAMOND,
            if pile.diamond == 1 {
                "Diamond"
            } else {
                "Diamonds"
            },
            NamedColor::Aqua,
        ),
        (
            pile.emerald,
            &Item::EMERALD,
            if pile.emerald == 1 {
                "Emerald"
            } else {
                "Emeralds"
            },
            NamedColor::Green,
        ),
    ];
    for (amount, item, name, color) in lines {
        if amount == 0 {
            continue;
        }
        let mut left = amount;
        while left > 0 {
            let n = left.min(64);
            player
                .inventory
                .offer_or_drop_stack(ItemStack::new(n as u8, item), player);
            left -= n;
        }
        player.send_system_message(
            &TextComponent::text(format!("+{amount} {name}")).color_named(color),
        );
    }
}

fn grant_item(player: &Player, item: ShopItem, team: TeamColor) {
    if item.is_permanent_armor() {
        equip_armor(player, item);
        return;
    }
    let mut stack = ItemStack::new(item.amount(), item.display_item_for(team));
    match item {
        ShopItem::StoneSword | ShopItem::IronSword | ShopItem::DiamondSword => {
            stack.add_enchantment(&Enchantment::SHARPNESS, 1);
        }
        ShopItem::Pickaxe | ShopItem::Axe => {
            stack.add_enchantment(&Enchantment::EFFICIENCY, 1);
        }
        _ => {}
    }
    player.inventory.offer_or_drop_stack(stack, player);
}

fn equip_armor(player: &Player, item: ShopItem) {
    let (legs, feet) = match item {
        ShopItem::ChainmailArmor => (&Item::CHAINMAIL_LEGGINGS, &Item::CHAINMAIL_BOOTS),
        ShopItem::IronArmor => (&Item::IRON_LEGGINGS, &Item::IRON_BOOTS),
        ShopItem::DiamondArmor => (&Item::DIAMOND_LEGGINGS, &Item::DIAMOND_BOOTS),
        _ => return,
    };
    for (slot, piece) in [(EquipmentSlot::LEGS, legs), (EquipmentSlot::FEET, feet)] {
        let mut stack = ItemStack::new(1, piece);
        stack.add_enchantment(&Enchantment::PROTECTION, 1);
        {
            let mut eq = player
                .inventory
                .entity_equipment
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            eq.put(&slot, stack.clone());
        }
        let inv_slot = slot.get_offset_entity_slot_id(PlayerInventory::MAIN_SIZE as i32);
        player
            .living_entity
            .send_equipment_changes(&[(slot, stack.clone())]);
        player.try_send_slot_set_packet(&CSetPlayerInventory::new(VarInt(inv_slot), &stack.into()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quick_buy_wool_is_first_item_slot() {
        match shop_click(ShopCategory::QuickBuy, 19) {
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
    fn hypixel_item_grid_skips_margins() {
        assert!(shop_click(ShopCategory::QuickBuy, 18).is_none());
        assert!(shop_click(ShopCategory::QuickBuy, 26).is_none());
        assert_eq!(
            shop_click(ShopCategory::QuickBuy, 19),
            Some(ShopAction::Buy(ShopItem::Wool))
        );
    }

    #[test]
    fn upgrade_slots() {
        assert_eq!(upgrade_click(1), Some(UpgradeKind::Sharpness));
        assert_eq!(
            upgrade_click(19),
            Some(UpgradeKind::Trap(TrapKind::ItsATrap))
        );
    }

    #[test]
    fn fill_shop_hypixel_layout() {
        let inv = PluginInventory::new(54);
        fill_shop(
            &inv,
            ShopCategory::QuickBuy,
            TeamColor::Red,
            &BwInventory::starter(),
        );
        assert_eq!(inv.get_stack(0).item.id, Item::NETHER_STAR.id);
        assert_eq!(inv.get_stack(1).item.id, Item::TERRACOTTA.id);
        assert_eq!(inv.get_stack(2).item.id, Item::GOLDEN_SWORD.id);
        assert_eq!(inv.get_stack(6).item.id, Item::BREWING_STAND.id);
        assert_eq!(inv.get_stack(9).item.id, Item::LIME_STAINED_GLASS_PANE.id);
        assert_eq!(inv.get_stack(10).item.id, Item::GRAY_STAINED_GLASS_PANE.id);
        assert_eq!(inv.get_stack(19).item.id, Item::RED_WOOL.id);
        assert!(inv.get_stack(18).is_empty());
    }
}
