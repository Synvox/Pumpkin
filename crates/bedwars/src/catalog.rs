//! Hypixel 4v4v4v4 shop items, prices, and tool ladders.

use pumpkin_data::item::Item;

use crate::team::TeamColor;

/// Currency used at the item shop or team upgrades NPC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Currency {
    Iron,
    Gold,
    Diamond,
    Emerald,
}

impl Currency {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Iron => "Iron",
            Self::Gold => "Gold",
            Self::Diamond => "Diamond",
            Self::Emerald => "Emerald",
        }
    }
}

/// A priced shop entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Price {
    pub amount: u16,
    pub currency: Currency,
}

impl Price {
    pub const fn iron(amount: u16) -> Self {
        Self {
            amount,
            currency: Currency::Iron,
        }
    }

    pub const fn gold(amount: u16) -> Self {
        Self {
            amount,
            currency: Currency::Gold,
        }
    }

    pub const fn diamond(amount: u16) -> Self {
        Self {
            amount,
            currency: Currency::Diamond,
        }
    }

    pub const fn emerald(amount: u16) -> Self {
        Self {
            amount,
            currency: Currency::Emerald,
        }
    }
}

/// Permanent armor purchased from the shop. Kept on death.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ArmorTier {
    Leather,
    Chainmail,
    Iron,
    Diamond,
}

/// Pickaxe ladder. Permanent; drops one tier on death.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PickaxeTier {
    None,
    Wood,
    Iron,
    Gold,
    Diamond,
}

impl PickaxeTier {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::Wood,
            Self::Wood => Self::Iron,
            Self::Iron => Self::Gold,
            Self::Gold | Self::Diamond => Self::Diamond,
        }
    }

    #[must_use]
    pub const fn downgrade(self) -> Self {
        match self {
            Self::None | Self::Wood => Self::None,
            Self::Iron => Self::Wood,
            Self::Gold => Self::Iron,
            Self::Diamond => Self::Gold,
        }
    }

    #[must_use]
    pub const fn buy_price(self) -> Option<Price> {
        match self {
            Self::None => None,
            Self::Wood => Some(Price::iron(10)),
            Self::Iron => Some(Price::iron(10)),
            Self::Gold => Some(Price::gold(3)),
            Self::Diamond => Some(Price::gold(6)),
        }
    }
}

/// Axe ladder. Permanent; drops one tier on death.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AxeTier {
    None,
    Wood,
    Stone,
    Iron,
    Diamond,
}

impl AxeTier {
    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::None => Self::Wood,
            Self::Wood => Self::Stone,
            Self::Stone => Self::Iron,
            Self::Iron | Self::Diamond => Self::Diamond,
        }
    }

    #[must_use]
    pub const fn downgrade(self) -> Self {
        match self {
            Self::None | Self::Wood => Self::None,
            Self::Stone => Self::Wood,
            Self::Iron => Self::Stone,
            Self::Diamond => Self::Iron,
        }
    }

    #[must_use]
    pub const fn buy_price(self) -> Option<Price> {
        match self {
            Self::None => None,
            Self::Wood => Some(Price::iron(10)),
            Self::Stone => Some(Price::iron(10)),
            Self::Iron => Some(Price::gold(3)),
            Self::Diamond => Some(Price::gold(6)),
        }
    }
}

/// Item-shop catalog entry (Hypixel 4v4v4v4 prices).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShopItem {
    Wool,
    Terracotta,
    BlastProofGlass,
    EndStone,
    Ladder,
    OakPlanks,
    Obsidian,
    StoneSword,
    IronSword,
    DiamondSword,
    KnockbackStick,
    ChainmailArmor,
    IronArmor,
    DiamondArmor,
    Shears,
    Pickaxe,
    Axe,
    Arrow,
    Bow,
    PowerBow,
    PunchBow,
    SpeedPotion,
    JumpPotion,
    InvisPotion,
    GoldenApple,
    Bedbug,
    DreamDefender,
    Fireball,
    Tnt,
    EnderPearl,
    WaterBucket,
    BridgeEgg,
    MagicMilk,
    Sponge,
    PopupTower,
}

impl ShopItem {
    pub const ALL: [Self; 35] = [
        Self::Wool,
        Self::Terracotta,
        Self::BlastProofGlass,
        Self::EndStone,
        Self::Ladder,
        Self::OakPlanks,
        Self::Obsidian,
        Self::StoneSword,
        Self::IronSword,
        Self::DiamondSword,
        Self::KnockbackStick,
        Self::ChainmailArmor,
        Self::IronArmor,
        Self::DiamondArmor,
        Self::Shears,
        Self::Pickaxe,
        Self::Axe,
        Self::Arrow,
        Self::Bow,
        Self::PowerBow,
        Self::PunchBow,
        Self::SpeedPotion,
        Self::JumpPotion,
        Self::InvisPotion,
        Self::GoldenApple,
        Self::Bedbug,
        Self::DreamDefender,
        Self::Fireball,
        Self::Tnt,
        Self::EnderPearl,
        Self::WaterBucket,
        Self::BridgeEgg,
        Self::MagicMilk,
        Self::Sponge,
        Self::PopupTower,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Wool => "Wool",
            Self::Terracotta => "Terracotta",
            Self::BlastProofGlass => "Blast-Proof Glass",
            Self::EndStone => "End Stone",
            Self::Ladder => "Ladder",
            Self::OakPlanks => "Oak Planks",
            Self::Obsidian => "Obsidian",
            Self::StoneSword => "Stone Sword",
            Self::IronSword => "Iron Sword",
            Self::DiamondSword => "Diamond Sword",
            Self::KnockbackStick => "Knockback Stick",
            Self::ChainmailArmor => "Chainmail Armor",
            Self::IronArmor => "Iron Armor",
            Self::DiamondArmor => "Diamond Armor",
            Self::Shears => "Shears",
            Self::Pickaxe => "Pickaxe",
            Self::Axe => "Axe",
            Self::Arrow => "Arrow",
            Self::Bow => "Bow",
            Self::PowerBow => "Bow (Power I)",
            Self::PunchBow => "Bow (Punch I Power I)",
            Self::SpeedPotion => "Speed II Potion (45s)",
            Self::JumpPotion => "Jump V Potion (45s)",
            Self::InvisPotion => "Invisibility Potion (30s)",
            Self::GoldenApple => "Golden Apple",
            Self::Bedbug => "Bedbug",
            Self::DreamDefender => "Dream Defender",
            Self::Fireball => "Fireball",
            Self::Tnt => "TNT",
            Self::EnderPearl => "Ender Pearl",
            Self::WaterBucket => "Water Bucket",
            Self::BridgeEgg => "Bridge Egg",
            Self::MagicMilk => "Magic Milk",
            Self::Sponge => "Sponge",
            Self::PopupTower => "Compact Pop-Up Tower",
        }
    }

    #[must_use]
    pub const fn category(self) -> ShopCategory {
        match self {
            Self::Wool
            | Self::Terracotta
            | Self::BlastProofGlass
            | Self::EndStone
            | Self::Ladder
            | Self::OakPlanks
            | Self::Obsidian => ShopCategory::Blocks,
            Self::StoneSword | Self::IronSword | Self::DiamondSword | Self::KnockbackStick => {
                ShopCategory::Melee
            }
            Self::ChainmailArmor | Self::IronArmor | Self::DiamondArmor => ShopCategory::Armor,
            Self::Shears | Self::Pickaxe | Self::Axe => ShopCategory::Tools,
            Self::Arrow | Self::Bow | Self::PowerBow | Self::PunchBow => ShopCategory::Ranged,
            Self::SpeedPotion | Self::JumpPotion | Self::InvisPotion => ShopCategory::Potions,
            Self::GoldenApple
            | Self::Bedbug
            | Self::DreamDefender
            | Self::Fireball
            | Self::Tnt
            | Self::EnderPearl
            | Self::WaterBucket
            | Self::BridgeEgg
            | Self::MagicMilk
            | Self::Sponge
            | Self::PopupTower => ShopCategory::Utility,
        }
    }

    #[must_use]
    pub const fn price(self) -> Price {
        match self {
            Self::Wool => Price::iron(4),
            Self::Terracotta => Price::iron(12),
            Self::BlastProofGlass => Price::iron(12),
            Self::EndStone => Price::iron(24),
            Self::Ladder => Price::iron(4),
            Self::OakPlanks => Price::gold(4),
            Self::Obsidian => Price::emerald(4),
            Self::StoneSword => Price::iron(10),
            Self::IronSword => Price::gold(7),
            Self::DiamondSword => Price::emerald(4),
            Self::KnockbackStick => Price::gold(5),
            Self::ChainmailArmor => Price::iron(30),
            Self::IronArmor => Price::gold(12),
            Self::DiamondArmor => Price::emerald(6),
            Self::Shears => Price::iron(20),
            Self::Pickaxe | Self::Axe => Price::iron(10),
            Self::Arrow => Price::gold(2),
            Self::Bow => Price::gold(12),
            Self::PowerBow => Price::gold(20),
            Self::PunchBow => Price::emerald(6),
            Self::SpeedPotion | Self::JumpPotion => Price::emerald(1),
            Self::InvisPotion => Price::emerald(2),
            Self::GoldenApple | Self::Sponge => Price::gold(3),
            Self::Bedbug => Price::iron(30),
            Self::DreamDefender => Price::iron(120),
            Self::Fireball => Price::iron(40),
            Self::Tnt => Price::gold(8),
            Self::EnderPearl => Price::emerald(4),
            Self::WaterBucket => Price::gold(3),
            Self::BridgeEgg => Price::emerald(1),
            Self::MagicMilk => Price::gold(4),
            Self::PopupTower => Price::iron(24),
        }
    }

    #[must_use]
    pub const fn amount(self) -> u8 {
        match self {
            Self::Wool | Self::Terracotta | Self::OakPlanks => 16,
            Self::BlastProofGlass | Self::Obsidian | Self::Sponge => 4,
            Self::EndStone => 12,
            Self::Ladder => 8,
            Self::Arrow => 6,
            _ => 1,
        }
    }

    #[must_use]
    pub const fn is_permanent_armor(self) -> bool {
        matches!(
            self,
            Self::ChainmailArmor | Self::IronArmor | Self::DiamondArmor
        )
    }

    #[must_use]
    pub const fn armor_tier(self) -> Option<ArmorTier> {
        match self {
            Self::ChainmailArmor => Some(ArmorTier::Chainmail),
            Self::IronArmor => Some(ArmorTier::Iron),
            Self::DiamondArmor => Some(ArmorTier::Diamond),
            _ => None,
        }
    }

    /// Vanilla item shown in the shop chest GUI.
    #[must_use]
    pub const fn display_item(self) -> &'static Item {
        self.display_item_for(TeamColor::Red)
    }

    /// Team-coloured wool / terracotta / glass, otherwise the catalogue icon.
    #[must_use]
    pub const fn display_item_for(self, team: TeamColor) -> &'static Item {
        match self {
            Self::Wool => team.wool_item(),
            Self::Terracotta => team.terracotta_item(),
            Self::BlastProofGlass => team.glass_item(),
            Self::EndStone => &Item::END_STONE,
            Self::Ladder => &Item::LADDER,
            Self::OakPlanks => &Item::OAK_PLANKS,
            Self::Obsidian => &Item::OBSIDIAN,
            Self::StoneSword => &Item::STONE_SWORD,
            Self::IronSword => &Item::IRON_SWORD,
            Self::DiamondSword => &Item::DIAMOND_SWORD,
            Self::KnockbackStick => &Item::STICK,
            Self::ChainmailArmor => &Item::CHAINMAIL_BOOTS,
            Self::IronArmor => &Item::IRON_BOOTS,
            Self::DiamondArmor => &Item::DIAMOND_BOOTS,
            Self::Shears => &Item::SHEARS,
            Self::Pickaxe => &Item::WOODEN_PICKAXE,
            Self::Axe => &Item::WOODEN_AXE,
            Self::Arrow => &Item::ARROW,
            Self::Bow | Self::PowerBow | Self::PunchBow => &Item::BOW,
            Self::SpeedPotion | Self::JumpPotion | Self::InvisPotion => &Item::POTION,
            Self::GoldenApple => &Item::GOLDEN_APPLE,
            Self::Bedbug => &Item::SILVERFISH_SPAWN_EGG,
            Self::DreamDefender => &Item::IRON_GOLEM_SPAWN_EGG,
            Self::Fireball => &Item::FIRE_CHARGE,
            Self::Tnt => &Item::TNT,
            Self::EnderPearl => &Item::ENDER_PEARL,
            Self::WaterBucket => &Item::WATER_BUCKET,
            Self::BridgeEgg => &Item::EGG,
            Self::MagicMilk => &Item::MILK_BUCKET,
            Self::Sponge => &Item::SPONGE,
            Self::PopupTower => &Item::CHEST,
        }
    }
}

/// Shop GUI categories, including Quick Buy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShopCategory {
    QuickBuy,
    Blocks,
    Melee,
    Armor,
    Tools,
    Ranged,
    Potions,
    Utility,
}

impl ShopCategory {
    pub const ALL: [Self; 8] = [
        Self::QuickBuy,
        Self::Blocks,
        Self::Melee,
        Self::Armor,
        Self::Tools,
        Self::Ranged,
        Self::Potions,
        Self::Utility,
    ];

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::QuickBuy => "Quick Buy",
            Self::Blocks => "Blocks",
            Self::Melee => "Melee",
            Self::Armor => "Armor",
            Self::Tools => "Tools",
            Self::Ranged => "Ranged",
            Self::Potions => "Potions",
            Self::Utility => "Utility",
        }
    }
}

/// Default Hypixel Quick Buy layout (7×3 item grid in rows 2–4).
#[must_use]
pub fn default_quick_buy() -> [Option<ShopItem>; 21] {
    [
        Some(ShopItem::Wool),
        Some(ShopItem::StoneSword),
        Some(ShopItem::ChainmailArmor),
        Some(ShopItem::Pickaxe),
        Some(ShopItem::Bow),
        Some(ShopItem::SpeedPotion),
        Some(ShopItem::Tnt),
        Some(ShopItem::Terracotta),
        Some(ShopItem::IronSword),
        Some(ShopItem::IronArmor),
        Some(ShopItem::Axe),
        Some(ShopItem::Arrow),
        Some(ShopItem::JumpPotion),
        Some(ShopItem::Fireball),
        Some(ShopItem::OakPlanks),
        Some(ShopItem::Shears),
        Some(ShopItem::GoldenApple),
        Some(ShopItem::EnderPearl),
        Some(ShopItem::EndStone),
        Some(ShopItem::WaterBucket),
        Some(ShopItem::DreamDefender),
    ]
}

/// Block kind stored in the arena grid (simulation + reset).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BwBlock {
    Air,
    Wool(TeamColor),
    Terracotta(TeamColor),
    Glass(TeamColor),
    EndStone,
    OakPlanks,
    Obsidian,
    Ladder,
    Bed(TeamColor),
    BedHead(TeamColor),
    IronBlock,
    GoldBlock,
    DiamondBlock,
    EmeraldBlock,
    Stone,
    Sandstone,
    OakLog,
    OakLeaves,
    Grass,
    Dirt,
    Water,
    Map(u16),
}

impl BwBlock {
    #[must_use]
    pub const fn is_air(self) -> bool {
        matches!(self, Self::Air | Self::Water)
    }

    #[must_use]
    pub const fn is_bed(self) -> bool {
        matches!(self, Self::Bed(_) | Self::BedHead(_))
    }

    #[must_use]
    pub const fn bed_team(self) -> Option<TeamColor> {
        match self {
            Self::Bed(c) | Self::BedHead(c) => Some(c),
            _ => None,
        }
    }

    /// TNT and fireballs skip glass and obsidian.
    #[must_use]
    pub const fn blast_proof(self) -> bool {
        matches!(self, Self::Glass(_) | Self::Obsidian)
    }

    #[must_use]
    pub const fn modern_name(self) -> &'static str {
        match self {
            Self::Air | Self::Map(_) => "air",
            Self::Wool(c) => c.wool_block_name(),
            Self::Terracotta(c) => c.terracotta_block_name(),
            Self::Glass(c) => c.glass_block_name(),
            Self::EndStone => "end_stone",
            Self::OakPlanks => "oak_planks",
            Self::Obsidian => "obsidian",
            Self::Ladder => "ladder",
            Self::Bed(c) | Self::BedHead(c) => c.bed_block_name(),
            Self::IronBlock => "iron_block",
            Self::GoldBlock => "gold_block",
            Self::DiamondBlock => "diamond_block",
            Self::EmeraldBlock => "emerald_block",
            Self::Stone => "stone",
            Self::Sandstone => "sandstone",
            Self::OakLog => "oak_log",
            Self::OakLeaves => "oak_leaves",
            Self::Grass => "grass_block",
            Self::Dirt => "dirt",
            Self::Water => "water",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hypixel_block_prices() {
        assert_eq!(ShopItem::Wool.price(), Price::iron(4));
        assert_eq!(ShopItem::Wool.amount(), 16);
        assert_eq!(ShopItem::Terracotta.price(), Price::iron(12));
        assert_eq!(ShopItem::BlastProofGlass.price(), Price::iron(12));
        assert_eq!(ShopItem::EndStone.price(), Price::iron(24));
        assert_eq!(ShopItem::Ladder.price(), Price::iron(4));
        assert_eq!(ShopItem::OakPlanks.price(), Price::gold(4));
        assert_eq!(ShopItem::Obsidian.price(), Price::emerald(4));
    }

    #[test]
    fn hypixel_melee_and_armor_prices() {
        assert_eq!(ShopItem::StoneSword.price(), Price::iron(10));
        assert_eq!(ShopItem::IronSword.price(), Price::gold(7));
        assert_eq!(ShopItem::DiamondSword.price(), Price::emerald(4));
        assert_eq!(ShopItem::KnockbackStick.price(), Price::gold(5));
        assert_eq!(ShopItem::ChainmailArmor.price(), Price::iron(30));
        assert_eq!(ShopItem::IronArmor.price(), Price::gold(12));
        assert_eq!(ShopItem::DiamondArmor.price(), Price::emerald(6));
    }

    #[test]
    fn hypixel_utility_4v4v4v4_prices() {
        assert_eq!(ShopItem::Tnt.price(), Price::gold(8));
        assert_eq!(ShopItem::BridgeEgg.price(), Price::emerald(1));
        assert_eq!(ShopItem::Fireball.price(), Price::iron(40));
        assert_eq!(ShopItem::PopupTower.price(), Price::iron(24));
        assert_eq!(ShopItem::MagicMilk.price(), Price::gold(4));
        assert_eq!(ShopItem::DreamDefender.price(), Price::iron(120));
    }

    #[test]
    fn tool_ladders() {
        assert_eq!(PickaxeTier::None.next(), PickaxeTier::Wood);
        assert_eq!(PickaxeTier::Diamond.downgrade(), PickaxeTier::Gold);
        assert_eq!(AxeTier::Wood.next(), AxeTier::Stone);
        assert_eq!(AxeTier::Diamond.downgrade(), AxeTier::Iron);
        assert_eq!(PickaxeTier::Gold.buy_price(), Some(Price::gold(3)));
        assert_eq!(AxeTier::Iron.buy_price(), Some(Price::gold(3)));
    }
}
