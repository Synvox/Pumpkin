//! Biome-driven block palettes and town themes.
//!
//! Materials follow the settlement biome. Each [`PaletteKind`] also selects a
//! WFC module set (timber-frame, Nordic stave, Moorish arcade, swamp stilts)
//! so a taiga town is not just oak houses with spruce swapped in.

use pumpkin_data::biome::Biome;
use pumpkin_data::{Block, BlockState};

use crate::wfc::WfcTheme;

/// Which wood-and-stone set a building uses.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum PaletteKind {
    Oak,
    Spruce,
    Sandstone,
    /// Mangrove swamp / wetland stilt town.
    Mangrove,
}

impl PaletteKind {
    /// Palette for a vanilla biome id.
    #[must_use]
    pub fn from_biome(biome: &Biome) -> Self {
        match biome.registry_id {
            "taiga"
            | "snowy_taiga"
            | "old_growth_pine_taiga"
            | "old_growth_spruce_taiga"
            | "grove"
            | "snowy_plains"
            | "snowy_slopes"
            | "ice_spikes"
            | "frozen_peaks"
            | "jagged_peaks"
            | "snowy_beach" => Self::Spruce,
            "desert" | "badlands" | "eroded_badlands" | "wooded_badlands" | "savanna"
            | "savanna_plateau" | "windswept_savanna" => Self::Sandstone,
            "swamp" | "mangrove_swamp" => Self::Mangrove,
            _ => Self::Oak,
        }
    }

    /// WFC module palette and adjacency rules for this biome.
    #[must_use]
    pub const fn wfc_theme(self) -> WfcTheme {
        match self {
            Self::Oak => WfcTheme::Timber,
            Self::Spruce => WfcTheme::Nordic,
            Self::Sandstone => WfcTheme::Moorish,
            Self::Mangrove => WfcTheme::Stilt,
        }
    }

    /// Desert / savanna towns use flat roofs and parapets.
    #[must_use]
    pub const fn is_desert(self) -> bool {
        matches!(self, Self::Sandstone)
    }

    /// Taiga / snow towns use stave walls and steep roofs.
    #[must_use]
    pub const fn is_nordic(self) -> bool {
        matches!(self, Self::Spruce)
    }

    /// Swamp towns stand on stilts and boardwalks.
    #[must_use]
    pub const fn is_stilt(self) -> bool {
        matches!(self, Self::Mangrove)
    }

    /// Short label for PNG titles.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Oak => "timber-frame",
            Self::Spruce => "nordic",
            Self::Sandstone => "moorish",
            Self::Mangrove => "stilt",
        }
    }
}

/// Concrete blocks for one palette.
#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub kind: PaletteKind,
    pub log: &'static BlockState,
    pub stripped: &'static BlockState,
    pub planks: &'static BlockState,
    pub stairs: &'static Block,
    pub slab: &'static BlockState,
    pub fence: &'static BlockState,
    pub wall_fill: &'static BlockState,
    pub plaster: &'static BlockState,
    pub cobble: &'static BlockState,
    pub mossy: &'static BlockState,
    pub bricks: &'static BlockState,
    pub mossy_bricks: &'static BlockState,
    pub cracked_bricks: &'static BlockState,
    pub brick_stairs: &'static Block,
    pub brick_wall: &'static BlockState,
    pub cobble_stairs: &'static Block,
    pub cobble_wall: &'static BlockState,
    pub roof: &'static Block,
    pub roof_slab: &'static BlockState,
    pub path: &'static BlockState,
    pub gravel: &'static BlockState,
    pub sand: &'static BlockState,
    pub andesite: &'static BlockState,
    pub calcite: &'static BlockState,
    pub grass: &'static BlockState,
    pub leaves: &'static BlockState,
}

impl Palette {
    /// Builds the material set for `kind`.
    #[must_use]
    pub fn new(kind: PaletteKind) -> Self {
        match kind {
            PaletteKind::Oak => Self {
                kind,
                log: Block::OAK_LOG.default_state,
                stripped: Block::STRIPPED_OAK_LOG.default_state,
                planks: Block::OAK_PLANKS.default_state,
                stairs: &Block::OAK_STAIRS,
                slab: Block::OAK_SLAB.default_state,
                fence: Block::OAK_FENCE.default_state,
                wall_fill: Block::OAK_PLANKS.default_state,
                plaster: Block::WHITE_TERRACOTTA.default_state,
                cobble: Block::COBBLESTONE.default_state,
                mossy: Block::MOSSY_COBBLESTONE.default_state,
                bricks: Block::STONE_BRICKS.default_state,
                mossy_bricks: Block::MOSSY_STONE_BRICKS.default_state,
                cracked_bricks: Block::CRACKED_STONE_BRICKS.default_state,
                brick_stairs: &Block::STONE_BRICK_STAIRS,
                brick_wall: Block::STONE_BRICK_WALL.default_state,
                cobble_stairs: &Block::COBBLESTONE_STAIRS,
                cobble_wall: Block::COBBLESTONE_WALL.default_state,
                roof: &Block::DARK_OAK_STAIRS,
                roof_slab: Block::DARK_OAK_SLAB.default_state,
                path: Block::DIRT_PATH.default_state,
                gravel: Block::GRAVEL.default_state,
                sand: Block::SAND.default_state,
                andesite: Block::ANDESITE.default_state,
                calcite: Block::CALCITE.default_state,
                grass: Block::GRASS_BLOCK.default_state,
                leaves: Block::OAK_LEAVES.default_state,
            },
            PaletteKind::Spruce => Self {
                kind,
                log: Block::SPRUCE_LOG.default_state,
                stripped: Block::STRIPPED_SPRUCE_LOG.default_state,
                planks: Block::SPRUCE_PLANKS.default_state,
                stairs: &Block::SPRUCE_STAIRS,
                slab: Block::SPRUCE_SLAB.default_state,
                fence: Block::SPRUCE_FENCE.default_state,
                wall_fill: Block::SPRUCE_PLANKS.default_state,
                plaster: Block::LIGHT_GRAY_TERRACOTTA.default_state,
                cobble: Block::COBBLESTONE.default_state,
                mossy: Block::MOSSY_COBBLESTONE.default_state,
                bricks: Block::STONE_BRICKS.default_state,
                mossy_bricks: Block::MOSSY_STONE_BRICKS.default_state,
                cracked_bricks: Block::CRACKED_STONE_BRICKS.default_state,
                brick_stairs: &Block::STONE_BRICK_STAIRS,
                brick_wall: Block::STONE_BRICK_WALL.default_state,
                cobble_stairs: &Block::COBBLESTONE_STAIRS,
                cobble_wall: Block::COBBLESTONE_WALL.default_state,
                roof: &Block::SPRUCE_STAIRS,
                roof_slab: Block::SPRUCE_SLAB.default_state,
                path: Block::DIRT_PATH.default_state,
                gravel: Block::GRAVEL.default_state,
                sand: Block::SNOW_BLOCK.default_state,
                andesite: Block::ANDESITE.default_state,
                calcite: Block::CALCITE.default_state,
                grass: Block::GRASS_BLOCK.default_state,
                leaves: Block::SPRUCE_LEAVES.default_state,
            },
            PaletteKind::Sandstone => Self {
                kind,
                log: Block::SPRUCE_LOG.default_state,
                stripped: Block::STRIPPED_SPRUCE_LOG.default_state,
                planks: Block::SMOOTH_SANDSTONE.default_state,
                stairs: &Block::SANDSTONE_STAIRS,
                slab: Block::SANDSTONE_SLAB.default_state,
                fence: Block::SPRUCE_FENCE.default_state,
                wall_fill: Block::CUT_SANDSTONE.default_state,
                plaster: Block::SANDSTONE.default_state,
                cobble: Block::SANDSTONE.default_state,
                mossy: Block::SMOOTH_SANDSTONE.default_state,
                bricks: Block::CUT_SANDSTONE.default_state,
                mossy_bricks: Block::SANDSTONE.default_state,
                cracked_bricks: Block::SMOOTH_SANDSTONE.default_state,
                brick_stairs: &Block::SANDSTONE_STAIRS,
                brick_wall: Block::SANDSTONE_WALL.default_state,
                cobble_stairs: &Block::SANDSTONE_STAIRS,
                cobble_wall: Block::SANDSTONE_WALL.default_state,
                roof: &Block::SANDSTONE_STAIRS,
                roof_slab: Block::SMOOTH_SANDSTONE_SLAB.default_state,
                path: Block::SANDSTONE.default_state,
                gravel: Block::SAND.default_state,
                sand: Block::SAND.default_state,
                andesite: Block::SMOOTH_SANDSTONE.default_state,
                calcite: Block::SMOOTH_SANDSTONE.default_state,
                grass: Block::SAND.default_state,
                leaves: Block::DEAD_BUSH.default_state,
            },
            PaletteKind::Mangrove => Self {
                kind,
                log: Block::MANGROVE_LOG.default_state,
                stripped: Block::STRIPPED_MANGROVE_LOG.default_state,
                planks: Block::MANGROVE_PLANKS.default_state,
                stairs: &Block::MANGROVE_STAIRS,
                slab: Block::MANGROVE_SLAB.default_state,
                fence: Block::MANGROVE_FENCE.default_state,
                wall_fill: Block::MUD_BRICKS.default_state,
                plaster: Block::MUD_BRICKS.default_state,
                cobble: Block::MUD_BRICKS.default_state,
                mossy: Block::MOSSY_COBBLESTONE.default_state,
                bricks: Block::MUD_BRICKS.default_state,
                mossy_bricks: Block::MOSSY_STONE_BRICKS.default_state,
                cracked_bricks: Block::PACKED_MUD.default_state,
                brick_stairs: &Block::MUD_BRICK_STAIRS,
                brick_wall: Block::MUD_BRICK_WALL.default_state,
                cobble_stairs: &Block::MUD_BRICK_STAIRS,
                cobble_wall: Block::MUD_BRICK_WALL.default_state,
                roof: &Block::DARK_OAK_STAIRS,
                roof_slab: Block::DARK_OAK_SLAB.default_state,
                path: Block::MANGROVE_PLANKS.default_state,
                gravel: Block::MUD.default_state,
                sand: Block::MUD.default_state,
                andesite: Block::PACKED_MUD.default_state,
                calcite: Block::MUD_BRICKS.default_state,
                grass: Block::MUD.default_state,
                leaves: Block::MANGROVE_LEAVES.default_state,
            },
        }
    }

    /// Foundation / retaining block, with light aging.
    #[must_use]
    pub fn foundation(self, mossy: bool) -> &'static BlockState {
        if mossy { self.mossy } else { self.cobble }
    }

    /// Lower-city curtain and towers. Taiga uses cobble, desert sandstone,
    /// plains and harbour stay stone brick.
    #[must_use]
    pub fn city_masonry(self, variant: u8) -> &'static BlockState {
        match self.kind {
            PaletteKind::Spruce => match variant % 6 {
                0..=2 => self.cobble,
                3 => self.mossy,
                4 => self.andesite,
                _ => self.bricks,
            },
            PaletteKind::Sandstone | PaletteKind::Oak => self.masonry(variant),
            PaletteKind::Mangrove => match variant % 4 {
                0 | 1 => self.bricks,
                2 => self.andesite,
                _ => self.log,
            },
        }
    }

    /// Castle masonry, with light aging.
    #[must_use]
    pub fn masonry(self, variant: u8) -> &'static BlockState {
        if matches!(self.kind, PaletteKind::Sandstone) {
            return match variant % 7 {
                0..=2 => self.bricks,
                3 => self.cobble,
                4 => self.andesite,
                5 => self.mossy,
                _ => self.cracked_bricks,
            };
        }
        match variant % 13 {
            0..=3 => self.bricks,
            4 | 5 => self.cobble,
            6 => self.mossy_bricks,
            7 => self.cracked_bricks,
            8 => self.andesite,
            9 => self.mossy,
            10 => Block::TUFF.default_state,
            11 => Block::DEEPSLATE_BRICKS.default_state,
            _ => self.bricks,
        }
    }

    /// Mixed house masonry: stone, cobble, andesite, tuff and mossy variants.
    #[must_use]
    pub fn house_stone(self, variant: u8) -> &'static BlockState {
        if matches!(self.kind, PaletteKind::Sandstone) {
            return self.masonry(variant);
        }
        if matches!(self.kind, PaletteKind::Mangrove) {
            return match variant % 4 {
                0 | 1 => self.bricks,
                2 => self.planks,
                _ => self.log,
            };
        }
        match variant % 8 {
            0 | 1 => Block::STONE.default_state,
            2 => self.cobble,
            3 => self.andesite,
            4 => Block::TUFF.default_state,
            5 => self.mossy,
            6 => self.bricks,
            _ => self.cobble,
        }
    }

    /// Plaster infill, slightly varied so walls are not one flat color.
    #[must_use]
    pub fn infill(self, variant: u8) -> &'static BlockState {
        match self.kind {
            PaletteKind::Sandstone => self.plaster,
            PaletteKind::Spruce => {
                if variant % 5 == 0 {
                    self.calcite
                } else {
                    self.plaster
                }
            }
            PaletteKind::Oak => match variant % 5 {
                0 => self.calcite,
                1 => Block::BIRCH_PLANKS.default_state,
                _ => self.plaster,
            },
            PaletteKind::Mangrove => {
                if variant % 3 == 0 {
                    self.planks
                } else {
                    self.plaster
                }
            }
        }
    }
}

/// Stair block facing `dir` (the descending direction of the stair).
#[must_use]
pub fn stair_state(block: &Block, dir: crate::geom::Dir) -> &'static BlockState {
    use pumpkin_data::block_properties::{Half, HorizontalFacing, StairsProperties, StairsShape};
    let facing = match dir {
        crate::geom::Dir::North => HorizontalFacing::North,
        crate::geom::Dir::South => HorizontalFacing::South,
        crate::geom::Dir::East => HorizontalFacing::East,
        crate::geom::Dir::West => HorizontalFacing::West,
    };
    let props = StairsProperties {
        facing,
        half: Half::Bottom,
        shape: StairsShape::Straight,
        waterlogged: false,
    };
    BlockState::from_id(props.to_state_id(block))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_follows_biome() {
        assert_eq!(PaletteKind::from_biome(&Biome::PLAINS), PaletteKind::Oak);
        assert_eq!(PaletteKind::from_biome(&Biome::FOREST), PaletteKind::Oak);
        assert_eq!(PaletteKind::from_biome(&Biome::TAIGA), PaletteKind::Spruce);
        assert_eq!(
            PaletteKind::from_biome(&Biome::SNOWY_TAIGA),
            PaletteKind::Spruce
        );
        assert_eq!(
            PaletteKind::from_biome(&Biome::DESERT),
            PaletteKind::Sandstone
        );
        assert_eq!(
            PaletteKind::from_biome(&Biome::SAVANNA),
            PaletteKind::Sandstone
        );
        assert_eq!(
            PaletteKind::from_biome(&Biome::SWAMP),
            PaletteKind::Mangrove
        );
        assert_eq!(
            PaletteKind::from_biome(&Biome::MANGROVE_SWAMP),
            PaletteKind::Mangrove
        );
        assert_eq!(PaletteKind::Oak.wfc_theme(), crate::wfc::WfcTheme::Timber);
        assert_eq!(
            PaletteKind::Spruce.wfc_theme(),
            crate::wfc::WfcTheme::Nordic
        );
        assert_eq!(
            PaletteKind::Sandstone.wfc_theme(),
            crate::wfc::WfcTheme::Moorish
        );
        assert_eq!(
            PaletteKind::Mangrove.wfc_theme(),
            crate::wfc::WfcTheme::Stilt
        );
    }
}
