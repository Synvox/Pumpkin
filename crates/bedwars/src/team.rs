//! Four 4v4v4v4 teams and their Hypixel colours.

use pumpkin_data::item::Item;
use pumpkin_util::text::color::NamedColor;
use serde::{Deserialize, Serialize};

/// One of the four 4v4v4v4 teams.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TeamColor {
    Red,
    Blue,
    Green,
    Yellow,
}

impl TeamColor {
    pub const ALL: [Self; 4] = [Self::Red, Self::Blue, Self::Green, Self::Yellow];
    pub const MAX_PLAYERS: usize = 4;

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Red => "Red",
            Self::Blue => "Blue",
            Self::Green => "Green",
            Self::Yellow => "Yellow",
        }
    }

    #[must_use]
    pub const fn letter(self) -> char {
        match self {
            Self::Red => 'R',
            Self::Blue => 'B',
            Self::Green => 'G',
            Self::Yellow => 'Y',
        }
    }

    #[must_use]
    pub const fn id(self) -> u8 {
        match self {
            Self::Red => 0,
            Self::Blue => 1,
            Self::Green => 2,
            Self::Yellow => 3,
        }
    }

    #[must_use]
    pub fn from_id(id: u8) -> Option<Self> {
        match id {
            0 => Some(Self::Red),
            1 => Some(Self::Blue),
            2 => Some(Self::Green),
            3 => Some(Self::Yellow),
            _ => None,
        }
    }

    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "red" | "r" => Some(Self::Red),
            "blue" | "b" => Some(Self::Blue),
            "green" | "g" | "lime" => Some(Self::Green),
            "yellow" | "y" => Some(Self::Yellow),
            _ => None,
        }
    }

    #[must_use]
    pub const fn chat_color(self) -> NamedColor {
        match self {
            Self::Red => NamedColor::Red,
            Self::Blue => NamedColor::Blue,
            Self::Green => NamedColor::Green,
            Self::Yellow => NamedColor::Yellow,
        }
    }

    #[must_use]
    pub const fn wool_item(self) -> &'static Item {
        match self {
            Self::Red => &Item::RED_WOOL,
            Self::Blue => &Item::BLUE_WOOL,
            Self::Green => &Item::LIME_WOOL,
            Self::Yellow => &Item::YELLOW_WOOL,
        }
    }

    #[must_use]
    pub const fn terracotta_item(self) -> &'static Item {
        match self {
            Self::Red => &Item::RED_TERRACOTTA,
            Self::Blue => &Item::BLUE_TERRACOTTA,
            Self::Green => &Item::LIME_TERRACOTTA,
            Self::Yellow => &Item::YELLOW_TERRACOTTA,
        }
    }

    #[must_use]
    pub const fn glass_item(self) -> &'static Item {
        match self {
            Self::Red => &Item::RED_STAINED_GLASS,
            Self::Blue => &Item::BLUE_STAINED_GLASS,
            Self::Green => &Item::LIME_STAINED_GLASS,
            Self::Yellow => &Item::YELLOW_STAINED_GLASS,
        }
    }

    #[must_use]
    pub const fn wool_block_name(self) -> &'static str {
        match self {
            Self::Red => "red_wool",
            Self::Blue => "blue_wool",
            Self::Green => "lime_wool",
            Self::Yellow => "yellow_wool",
        }
    }

    #[must_use]
    pub const fn terracotta_block_name(self) -> &'static str {
        match self {
            Self::Red => "red_terracotta",
            Self::Blue => "blue_terracotta",
            Self::Green => "lime_terracotta",
            Self::Yellow => "yellow_terracotta",
        }
    }

    #[must_use]
    pub const fn bed_block_name(self) -> &'static str {
        match self {
            Self::Red => "red_bed",
            Self::Blue => "blue_bed",
            Self::Green => "lime_bed",
            Self::Yellow => "yellow_bed",
        }
    }

    #[must_use]
    pub const fn glass_block_name(self) -> &'static str {
        match self {
            Self::Red => "red_stained_glass",
            Self::Blue => "blue_stained_glass",
            Self::Green => "lime_stained_glass",
            Self::Yellow => "yellow_stained_glass",
        }
    }

    /// 1.8 wool metadata for this team colour.
    #[must_use]
    pub const fn wool_meta(self) -> u8 {
        match self {
            Self::Red => 14,
            Self::Blue => 11,
            Self::Green => 5,
            Self::Yellow => 4,
        }
    }

    #[must_use]
    pub const fn leather_color_rgb(self) -> i32 {
        match self {
            Self::Red => 0xFF_55_55,
            Self::Blue => 0x55_55_FF,
            Self::Green => 0x55_FF_55,
            Self::Yellow => 0xFF_FF_55,
        }
    }

    #[must_use]
    pub const fn next(self) -> Self {
        match self {
            Self::Red => Self::Blue,
            Self::Blue => Self::Green,
            Self::Green => Self::Yellow,
            Self::Yellow => Self::Red,
        }
    }
}

impl core::fmt::Display for TeamColor {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn four_teams_round_trip() {
        for team in TeamColor::ALL {
            assert_eq!(TeamColor::from_id(team.id()), Some(team));
            assert_eq!(TeamColor::parse(team.name()), Some(team));
        }
        assert_eq!(TeamColor::parse("lime"), Some(TeamColor::Green));
        assert!(TeamColor::parse("purple").is_none());
    }
}
