//! 1.8.9 block ID + metadata → modern namespaced block states.

use pumpkin_data::{Block, BlockStateId};

use crate::catalog::BwBlock;
use crate::team::TeamColor;

const WOOL_NAMES: [&str; 16] = [
    "white_wool",
    "orange_wool",
    "magenta_wool",
    "light_blue_wool",
    "yellow_wool",
    "lime_wool",
    "pink_wool",
    "gray_wool",
    "light_gray_wool",
    "cyan_wool",
    "purple_wool",
    "blue_wool",
    "brown_wool",
    "green_wool",
    "red_wool",
    "black_wool",
];

const TERRACOTTA_NAMES: [&str; 16] = [
    "white_terracotta",
    "orange_terracotta",
    "magenta_terracotta",
    "light_blue_terracotta",
    "yellow_terracotta",
    "lime_terracotta",
    "pink_terracotta",
    "gray_terracotta",
    "light_gray_terracotta",
    "cyan_terracotta",
    "purple_terracotta",
    "blue_terracotta",
    "brown_terracotta",
    "green_terracotta",
    "red_terracotta",
    "black_terracotta",
];

const GLASS_NAMES: [&str; 16] = [
    "white_stained_glass",
    "orange_stained_glass",
    "magenta_stained_glass",
    "light_blue_stained_glass",
    "yellow_stained_glass",
    "lime_stained_glass",
    "pink_stained_glass",
    "gray_stained_glass",
    "light_gray_stained_glass",
    "cyan_stained_glass",
    "purple_stained_glass",
    "blue_stained_glass",
    "brown_stained_glass",
    "green_stained_glass",
    "red_stained_glass",
    "black_stained_glass",
];

const GLASS_PANE_NAMES: [&str; 16] = [
    "white_stained_glass_pane",
    "orange_stained_glass_pane",
    "magenta_stained_glass_pane",
    "light_blue_stained_glass_pane",
    "yellow_stained_glass_pane",
    "lime_stained_glass_pane",
    "pink_stained_glass_pane",
    "gray_stained_glass_pane",
    "light_gray_stained_glass_pane",
    "cyan_stained_glass_pane",
    "purple_stained_glass_pane",
    "blue_stained_glass_pane",
    "brown_stained_glass_pane",
    "green_stained_glass_pane",
    "red_stained_glass_pane",
    "black_stained_glass_pane",
];

const WOOD_NAMES: [&str; 6] = [
    "oak_planks",
    "spruce_planks",
    "birch_planks",
    "jungle_planks",
    "acacia_planks",
    "dark_oak_planks",
];

const LOG_NAMES: [&str; 4] = ["oak_log", "spruce_log", "birch_log", "jungle_log"];
const LEAVES_NAMES: [&str; 4] = [
    "oak_leaves",
    "spruce_leaves",
    "birch_leaves",
    "jungle_leaves",
];

/// Convert a 1.8.9 `(id, meta)` pair to a modern default block-state id.
#[must_use]
pub fn convert_state(id: u16, meta: u8) -> BlockStateId {
    let name = convert_name(id, meta);
    named_state(name, id, meta)
}

#[must_use]
pub fn convert_name(id: u16, meta: u8) -> &'static str {
    let m = (meta & 0x0F) as usize;
    match id {
        0 => "air",
        1 => match m {
            1 => "granite",
            2 => "polished_granite",
            3 => "diorite",
            4 => "polished_diorite",
            5 => "andesite",
            6 => "polished_andesite",
            _ => "stone",
        },
        2 => "grass_block",
        3 => match m {
            1 => "coarse_dirt",
            2 => "podzol",
            _ => "dirt",
        },
        4 => "cobblestone",
        5 => WOOD_NAMES[m.min(5)],
        7 => "bedrock",
        8 | 9 => "water",
        10 | 11 => "lava",
        12 => {
            if m == 1 {
                "red_sand"
            } else {
                "sand"
            }
        }
        13 => "gravel",
        14 => "gold_ore",
        15 => "iron_ore",
        16 => "coal_ore",
        17 => LOG_NAMES[m & 3],
        18 => LEAVES_NAMES[m & 3],
        19 => "sponge",
        20 => "glass",
        22 => "lapis_block",
        24 => "sandstone",
        26 => "red_bed",
        31 => match m {
            2 => "fern",
            0 => "dead_bush",
            _ => "short_grass",
        },
        32 => "dead_bush",
        37 => "dandelion",
        38 => flower_name(m),
        35 => WOOL_NAMES[m.min(15)],
        41 => "gold_block",
        42 => "iron_block",
        43 => slab_double(m),
        44 => slab_single(m),
        45 => "bricks",
        46 => "tnt",
        47 => "bookshelf",
        48 => "mossy_cobblestone",
        49 => "obsidian",
        50 => "torch",
        53 => "oak_stairs",
        54 => "chest",
        56 => "diamond_ore",
        57 => "diamond_block",
        58 => "crafting_table",
        63 => "oak_sign",
        65 => "ladder",
        67 => "cobblestone_stairs",
        68 => "oak_wall_sign",
        69 => "lever",
        77 => "stone_button",
        79 => "ice",
        80 => "snow_block",
        82 => "clay",
        85 => "oak_fence",
        87 => "netherrack",
        88 => "soul_sand",
        89 => "glowstone",
        106 => "vine",
        121 => "end_stone",
        95 => GLASS_NAMES[m.min(15)],
        98 => match m {
            1 => "mossy_stone_bricks",
            2 => "cracked_stone_bricks",
            3 => "chiseled_stone_bricks",
            _ => "stone_bricks",
        },
        108 => "brick_stairs",
        109 => "stone_brick_stairs",
        112 => "nether_bricks",
        125 => WOOD_NAMES[m.min(5)],
        126 => match m & 7 {
            1 => "spruce_slab",
            2 => "birch_slab",
            3 => "jungle_slab",
            4 => "acacia_slab",
            5 => "dark_oak_slab",
            _ => "oak_slab",
        },
        129 => "emerald_ore",
        130 => "ender_chest",
        131 => "tripwire_hook",
        132 => "tripwire",
        133 => "emerald_block",
        134 => "spruce_stairs",
        135 => "birch_stairs",
        136 => "jungle_stairs",
        139 => "cobblestone_wall",
        140 => "flower_pot",
        143 => "oak_button",
        144 => skull_name(m),
        155 => "quartz_block",
        156 => "quartz_stairs",
        159 => TERRACOTTA_NAMES[m.min(15)],
        160 => GLASS_PANE_NAMES[m.min(15)],
        161 => {
            if m & 1 == 1 {
                "dark_oak_leaves"
            } else {
                "acacia_leaves"
            }
        }
        162 => {
            if m & 1 == 1 {
                "dark_oak_log"
            } else {
                "acacia_log"
            }
        }
        163 => "acacia_stairs",
        164 => "dark_oak_stairs",
        168 => "prismarine",
        169 => "sea_lantern",
        170 => "hay_block",
        171 => match m {
            14 => "red_carpet",
            11 => "blue_carpet",
            5 => "lime_carpet",
            4 => "yellow_carpet",
            _ => "white_carpet",
        },
        172 => "terracotta",
        173 => "coal_block",
        174 => "packed_ice",
        175 => double_plant_name(m),
        176 => "white_banner",
        177 => "white_wall_banner",
        179 => "red_sandstone",
        181 => "red_sandstone",
        182 => "red_sandstone_slab",
        _ => "stone",
    }
}

const fn flower_name(meta: usize) -> &'static str {
    match meta {
        1 => "blue_orchid",
        2 => "allium",
        3 => "azure_bluet",
        4 => "red_tulip",
        5 => "orange_tulip",
        6 => "white_tulip",
        7 => "pink_tulip",
        8 => "oxeye_daisy",
        _ => "poppy",
    }
}

const fn skull_name(meta: usize) -> &'static str {
    match meta & 7 {
        1 => "wither_skeleton_skull",
        2 => "zombie_head",
        3 => "player_head",
        4 => "creeper_head",
        5 => "dragon_head",
        _ => "skeleton_skull",
    }
}

const fn double_plant_name(meta: usize) -> &'static str {
    match meta & 7 {
        1 => "lilac",
        2 => "tall_grass",
        3 => "large_fern",
        4 => "rose_bush",
        5 => "peony",
        _ => "sunflower",
    }
}

const fn slab_single(meta: usize) -> &'static str {
    match meta & 7 {
        1 => "sandstone_slab",
        2 => "oak_slab",
        3 => "cobblestone_slab",
        4 => "brick_slab",
        5 => "stone_brick_slab",
        6 => "nether_brick_slab",
        7 => "quartz_slab",
        _ => "smooth_stone_slab",
    }
}

const fn slab_double(meta: usize) -> &'static str {
    match meta & 7 {
        1 => "sandstone",
        2 => "oak_planks",
        3 => "cobblestone",
        4 => "bricks",
        5 => "stone_bricks",
        6 => "nether_bricks",
        7 => "quartz_block",
        _ => "smooth_stone",
    }
}

fn named_state(name: &str, id: u16, meta: u8) -> BlockStateId {
    let Some(block) = Block::from_name(name) else {
        return Block::STONE.default_state.id;
    };
    if id == 26 {
        return bed_state(block, meta);
    }
    if matches!(id, 53 | 67 | 108 | 109 | 134 | 135 | 136 | 156 | 163 | 164) {
        return stair_state(block, meta);
    }
    if matches!(id, 17 | 162) {
        return log_state(block, meta);
    }
    if id == 65 {
        return ladder_state(block, meta);
    }
    block.default_state.id
}

fn bed_state(block: &'static Block, meta: u8) -> BlockStateId {
    let facing = match meta & 3 {
        1 => "west",
        2 => "north",
        3 => "east",
        _ => "south",
    };
    let part = if meta & 8 != 0 { "head" } else { "foot" };
    with_props(block, &[("facing", facing), ("part", part)])
}

fn stair_state(block: &'static Block, meta: u8) -> BlockStateId {
    let facing = match meta & 3 {
        1 => "west",
        2 => "south",
        3 => "north",
        _ => "east",
    };
    let half = if meta & 4 != 0 { "top" } else { "bottom" };
    with_props(block, &[("facing", facing), ("half", half)])
}

fn log_state(block: &'static Block, meta: u8) -> BlockStateId {
    let axis = match (meta >> 2) & 3 {
        1 => "x",
        2 => "z",
        _ => "y",
    };
    with_props(block, &[("axis", axis)])
}

fn ladder_state(block: &'static Block, meta: u8) -> BlockStateId {
    let facing = match meta & 7 {
        3 => "south",
        4 => "west",
        5 => "east",
        _ => "north",
    };
    with_props(block, &[("facing", facing)])
}

fn with_props(block: &'static Block, pairs: &[(&str, &str)]) -> BlockStateId {
    let mut props = Vec::new();
    for (k, v) in pairs {
        if let Ok(p) = block.parse_property(k, v) {
            props.push(p);
        }
    }
    block
        .state_from_properties(&props)
        .map_or(block.default_state.id, |s| s.id)
}

/// Gameplay-facing block used by the arena overlay.
#[must_use]
pub fn to_bw_block(id: u16, meta: u8) -> BwBlock {
    let m = meta & 0x0F;
    match id {
        0 | 8 | 9 => BwBlock::Air,
        26 => {
            let color = color_from_wool_meta(14);
            if m & 8 != 0 {
                BwBlock::BedHead(color)
            } else {
                BwBlock::Bed(color)
            }
        }
        35 => BwBlock::Wool(color_from_wool_meta(m)),
        95 => BwBlock::Glass(color_from_wool_meta(m)),
        159 => BwBlock::Terracotta(color_from_wool_meta(m)),
        49 => BwBlock::Obsidian,
        5 => BwBlock::OakPlanks,
        121 => BwBlock::EndStone,
        65 => BwBlock::Ladder,
        41 => BwBlock::GoldBlock,
        42 => BwBlock::IronBlock,
        57 => BwBlock::DiamondBlock,
        133 => BwBlock::EmeraldBlock,
        2 => BwBlock::Grass,
        3 => BwBlock::Dirt,
        1 | 4 | 24 => BwBlock::Sandstone,
        17 => BwBlock::OakLog,
        18 => BwBlock::OakLeaves,
        other => {
            let state = convert_state(other, m);
            BwBlock::Map(state.as_u16())
        }
    }
}

#[must_use]
pub fn color_from_wool_meta(meta: u8) -> TeamColor {
    match meta {
        11 => TeamColor::Blue,
        5 => TeamColor::Green,
        4 => TeamColor::Yellow,
        _ => TeamColor::Red,
    }
}

/// 1.8 end stone id.
pub const END_STONE_ID: u16 = 121;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wool_and_clay_colours() {
        assert_eq!(convert_name(35, 14), "red_wool");
        assert_eq!(convert_name(35, 11), "blue_wool");
        assert_eq!(convert_name(35, 5), "lime_wool");
        assert_eq!(convert_name(35, 4), "yellow_wool");
        assert_eq!(convert_name(159, 14), "red_terracotta");
        assert_eq!(convert_name(95, 11), "blue_stained_glass");
        assert_eq!(to_bw_block(35, 14), BwBlock::Wool(TeamColor::Red));
    }

    #[test]
    fn beds_stairs_logs_slabs() {
        assert_eq!(convert_name(26, 0), "red_bed");
        let bed = convert_state(26, 8);
        assert_ne!(bed, Block::AIR.default_state.id);
        assert_eq!(convert_name(53, 0), "oak_stairs");
        assert_eq!(convert_name(17, 0), "oak_log");
        assert_eq!(convert_name(44, 0), "smooth_stone_slab");
        assert_eq!(convert_name(126, 0), "oak_slab");
        assert_eq!(convert_name(85, 0), "oak_fence");
        assert_eq!(convert_name(18, 0), "oak_leaves");
        assert_eq!(convert_name(121, 0), "end_stone");
    }

    #[test]
    fn convert_state_resolves() {
        let wool = convert_state(35, 14);
        assert_eq!(Block::from_state_id(wool).name, "red_wool");
        let glass = convert_state(95, 4);
        assert_eq!(Block::from_state_id(glass).name, "yellow_stained_glass");
        let end = convert_state(END_STONE_ID, 0);
        assert_eq!(Block::from_state_id(end).name, "end_stone");
    }

    #[test]
    fn tripwire_hook_is_not_stone() {
        assert_eq!(convert_name(131, 0), "tripwire_hook");
        let state = convert_state(131, 0);
        assert_ne!(state, Block::STONE.default_state.id);
        assert_eq!(Block::from_state_id(state).name, "tripwire_hook");
        let mapped = to_bw_block(131, 0);
        let BwBlock::Map(id) = mapped else {
            panic!("legacy 131 must stay a map prop, not a full cube, got {mapped:?}");
        };
        let props = BlockStateId::new_or_air(id).to_state();
        assert!(!props.is_full_cube() && !props.is_suffocating());
    }

    #[test]
    fn decorative_1_8_props_are_not_stone() {
        for (id, meta, name) in [
            (69, 0, "lever"),
            (77, 0, "stone_button"),
            (106, 0, "vine"),
            (132, 0, "tripwire"),
            (140, 0, "flower_pot"),
            (143, 0, "oak_button"),
            (144, 0, "skeleton_skull"),
            (176, 0, "white_banner"),
            (177, 0, "white_wall_banner"),
            (31, 1, "short_grass"),
            (32, 0, "dead_bush"),
            (37, 0, "dandelion"),
            (175, 0, "sunflower"),
        ] {
            assert_eq!(convert_name(id, meta), name, "legacy {id}");
            assert_ne!(
                convert_state(id, meta),
                Block::STONE.default_state.id,
                "legacy {id} ({name}) must not fall through to stone"
            );
        }
    }
}
