//! Civilian lots and building kinds. Facades use WFC; volumes are parametric.
//!
//! Round 41 mixes whole WFC buildings (cottages, longhouses, townhouses,
//! workshops, guildhalls) with the hand-coded house stamper.

use crate::geom::{Dir, Rect};
use crate::rng::TownRng;
use crate::wfc::{
    BuildingSpec, WfcArchetype, WfcCollapse, WfcTheme, collapse_building, collapse_facade_themed,
    mix_wfc,
};

thread_local! {
    static LOT_THEME: std::cell::Cell<WfcTheme> = const { std::cell::Cell::new(WfcTheme::Timber) };
}

/// Runs `f` with civilian lots collapsing against `theme`.
pub fn with_lot_theme<R>(theme: WfcTheme, f: impl FnOnce() -> R) -> R {
    LOT_THEME.with(|cell| {
        let prev = cell.replace(theme);
        let out = f();
        cell.set(prev);
        out
    })
}

fn current_theme() -> WfcTheme {
    LOT_THEME.with(std::cell::Cell::get)
}

/// Kind of civilian building.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum BuildingKind {
    Cottage,
    Timber,
    Townhouse,
    Longhouse,
    Church,
    Tavern,
    Blacksmith,
    Barn,
    Windmill,
    Stall,
    Monastery,
    Watchtower,
    Outpost,
    Cathedral,
    BellTower,
    TownHall,
    /// Riverside mill house with a water wheel (not a windmill).
    Watermill,
    /// Abbey winepress house with a cellar.
    Winepress,
    /// Taiga stave church with dragon-head gables.
    StaveChurch,
    /// Priory chapter house off the cloister.
    ChapterHouse,
    /// Priory scriptorium with desks and lecterns.
    Scriptorium,
    /// Timber hunting lodge with a hall and bedchambers.
    HuntingLodge,
    /// Wayside pilgrim chapel with a furnished nave.
    Chapel,
    /// Taiga smokehouse with hanging racks and a smoker.
    Smokehouse,
    /// Covered medieval bazaar hall (no minaret).
    Bazaar,
    /// Mangrove / swamp house on posts.
    StiltHouse,
    /// Fish stalls on a walkable pier.
    FishMarket,
}

impl BuildingKind {
    /// Typical footprint.
    #[must_use]
    pub const fn size(self) -> (i32, i32) {
        match self {
            Self::Cottage => (8, 7),
            Self::Timber => (10, 8),
            Self::Townhouse => (9, 8),
            Self::Longhouse => (18, 8),
            Self::Church => (16, 11),
            Self::Tavern => (13, 10),
            Self::Blacksmith => (11, 9),
            Self::Barn => (14, 10),
            Self::Windmill => (7, 7),
            Self::Stall => (5, 5),
            Self::Monastery => (18, 12),
            Self::Watchtower => (7, 7),
            Self::Outpost => (5, 5),
            Self::Cathedral => (32, 22),
            Self::BellTower => (5, 5),
            Self::TownHall => (14, 12),
            Self::Watermill => (7, 6),
            Self::Winepress => (9, 7),
            Self::StaveChurch => (15, 11),
            Self::ChapterHouse => (9, 7),
            Self::Scriptorium => (9, 7),
            Self::HuntingLodge => (12, 9),
            Self::Chapel => (11, 8),
            Self::Smokehouse => (8, 7),
            Self::Bazaar => (16, 12),
            Self::StiltHouse => (10, 8),
            Self::FishMarket => (9, 7),
        }
    }

    /// Storeys above the foundation (1 = cottage).
    #[must_use]
    pub const fn stories(self) -> i32 {
        match self {
            Self::Cottage
            | Self::Stall
            | Self::Barn
            | Self::Windmill
            | Self::Watermill
            | Self::Winepress
            | Self::StaveChurch
            | Self::Monastery
            | Self::ChapterHouse
            | Self::Scriptorium
            | Self::HuntingLodge
            | Self::Chapel
            | Self::Smokehouse
            | Self::StiltHouse
            | Self::FishMarket => 1,
            Self::Longhouse | Self::Blacksmith | Self::Cathedral => 1,
            Self::Tavern | Self::Church => 2,
            Self::Timber
            | Self::Townhouse
            | Self::Watchtower
            | Self::Outpost
            | Self::BellTower
            | Self::TownHall
            | Self::Bazaar => 3,
        }
    }

    /// Wall height above the local floor (not including roof).
    #[must_use]
    pub const fn wall_h(self) -> i32 {
        match self {
            Self::Stall => 3,
            Self::Cottage => 5,
            Self::Longhouse | Self::Blacksmith | Self::Barn => 6,
            Self::Timber => 11,
            Self::Tavern => 8,
            Self::Townhouse => 13,
            Self::Church => 8,
            Self::Windmill => 18,
            Self::Monastery => 9,
            Self::Watchtower => 16,
            Self::Outpost => 12,
            Self::Cathedral => 16,
            Self::BellTower => 18,
            Self::TownHall => 16,
            Self::Watermill => 8,
            Self::Winepress => 6,
            Self::StaveChurch => 8,
            Self::ChapterHouse => 7,
            Self::Scriptorium => 5,
            Self::HuntingLodge => 7,
            Self::Chapel => 7,
            Self::Smokehouse => 5,
            Self::Bazaar => 10,
            Self::StiltHouse => 6,
            Self::FishMarket => 4,
        }
    }

    /// Whether walls use a timber frame with plaster infill.
    #[must_use]
    pub const fn timber_frame(self) -> bool {
        matches!(
            self,
            Self::Cottage
                | Self::Timber
                | Self::Townhouse
                | Self::Tavern
                | Self::Longhouse
                | Self::Watermill
                | Self::Scriptorium
                | Self::HuntingLodge
                | Self::Smokehouse
                | Self::StiltHouse
        )
    }

    /// Civilian lots that pick a gable, hip or cross-gable roof.
    #[must_use]
    pub const fn varies_roof(self) -> bool {
        matches!(
            self,
            Self::Cottage
                | Self::Timber
                | Self::Townhouse
                | Self::Longhouse
                | Self::Tavern
                | Self::Blacksmith
                | Self::Barn
                | Self::HuntingLodge
                | Self::Scriptorium
                | Self::ChapterHouse
                | Self::Winepress
                | Self::Chapel
                | Self::Smokehouse
                | Self::StiltHouse
        )
    }

    /// Lots whose eave ring is a 1-block house roof/jetty, not a custom mass.
    #[must_use]
    pub const fn uses_house_overhang(self) -> bool {
        matches!(
            self,
            Self::Cottage
                | Self::Timber
                | Self::Townhouse
                | Self::Longhouse
                | Self::Tavern
                | Self::Barn
                | Self::HuntingLodge
                | Self::Scriptorium
                | Self::Blacksmith
                | Self::Smokehouse
                | Self::StiltHouse
                | Self::Bazaar
        )
    }
}

/// Which WFC archetype a civilian lot should stamp, if any.
///
/// Mixes with hand-coded houses: about half of cottages, timber frames,
/// townhouses, longhouses and smithies. Layout (footprint, kind) is unchanged
/// so [`crate::plan::PLAN_CACHE_VERSION`] stays put.
#[must_use]
pub fn wfc_archetype_for(kind: BuildingKind, seed: u64) -> Option<WfcArchetype> {
    match kind {
        BuildingKind::Smokehouse => return Some(WfcArchetype::Smokehouse),
        BuildingKind::Bazaar => return Some(WfcArchetype::Bazaar),
        BuildingKind::StiltHouse => return Some(WfcArchetype::StiltHouse),
        BuildingKind::FishMarket => return Some(WfcArchetype::FishMarket),
        BuildingKind::Cottage
        | BuildingKind::Timber
        | BuildingKind::Townhouse
        | BuildingKind::Longhouse
        | BuildingKind::Blacksmith => {}
        _ => return None,
    }
    let theme = current_theme();
    if theme == WfcTheme::Timber && !mix_wfc(seed) {
        return None;
    }
    Some(match kind {
        BuildingKind::Blacksmith => WfcArchetype::Workshop,
        BuildingKind::Longhouse if seed % 7 == 0 && theme == WfcTheme::Timber => {
            WfcArchetype::Guildhall
        }
        BuildingKind::Longhouse => WfcArchetype::Longhouse,
        BuildingKind::Townhouse | BuildingKind::Timber => WfcArchetype::Townhouse,
        BuildingKind::Cottage => WfcArchetype::Cottage,
        _ => return None,
    })
}

/// Pitched roof form for a civilian lot. Desert lots stay flat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HouseRoofKind {
    Gable,
    Hip,
    CrossGable,
}

/// A placed building lot.
#[derive(Clone, Debug)]
pub struct Lot {
    pub id: u16,
    pub kind: BuildingKind,
    pub rect: Rect,
    pub facing: Dir,
    pub seed: u64,
    /// Collapsed front facade, row-major, height = 3.
    pub facade: Vec<u8>,
    /// Whole-building WFC grid when this lot is a mixed WFC house.
    pub wfc: Option<WfcCollapse>,
}

impl Lot {
    /// Builds a lot and collapses its front facade.
    #[must_use]
    pub fn new(id: u16, kind: BuildingKind, rect: Rect, facing: Dir, seed: u64) -> Self {
        Self::build(id, kind, rect, facing, seed, wfc_archetype_for(kind, seed))
    }

    /// Scene POI on a slope: skip WFC so the envelope can terrace without leaks.
    #[must_use]
    pub fn plain_new(id: u16, kind: BuildingKind, rect: Rect, facing: Dir, seed: u64) -> Self {
        Self::build(id, kind, rect, facing, seed, None)
    }

    /// Builds a lot that always collapses the given WFC archetype.
    #[must_use]
    pub fn wfc_new(
        id: u16,
        kind: BuildingKind,
        rect: Rect,
        facing: Dir,
        seed: u64,
        archetype: WfcArchetype,
    ) -> Self {
        Self::build(id, kind, rect, facing, seed, Some(archetype))
    }

    fn build(
        id: u16,
        kind: BuildingKind,
        rect: Rect,
        facing: Dir,
        seed: u64,
        archetype: Option<WfcArchetype>,
    ) -> Self {
        let mut rng = TownRng::new(seed);
        let width = match facing {
            Dir::North | Dir::South => rect.width(),
            Dir::East | Dir::West => rect.depth(),
        } as usize;
        let door = width / 2;
        let theme = current_theme();
        let facade = collapse_facade_themed(&mut rng, width.max(3), 3, Some(door), theme);
        let wfc = archetype.map(|arch| {
            let mut wrng = TownRng::salted(seed, 0x051F_CB1D, u64::from(id));
            let pitch = if theme == WfcTheme::Nordic || (seed >> 3) % 3 == 0 {
                2
            } else {
                1
            };
            collapse_building(
                &mut wrng,
                BuildingSpec::for_theme(arch, rect, facing, pitch, theme),
            )
        });
        Self {
            id,
            kind,
            rect,
            facing,
            seed,
            facade,
            wfc,
        }
    }

    /// Jetty / eave overhang, including WFC guildhalls on civic lots.
    #[must_use]
    pub fn uses_overhang(&self) -> bool {
        self.kind.uses_house_overhang()
            || self.wfc.as_ref().is_some_and(|wfc| wfc.archetype.jetties())
    }

    /// Wall height used by the stamper and eave ring.
    #[must_use]
    pub fn wall_h(&self) -> i32 {
        self.wfc
            .as_ref()
            .map_or(self.kind.wall_h(), |wfc| wfc.archetype.wall_h())
    }

    /// Storeys used by the stamper.
    #[must_use]
    pub fn stories(&self) -> i32 {
        self.wfc
            .as_ref()
            .map_or(self.kind.stories(), |wfc| wfc.archetype.stories())
    }

    /// Roof form from the lot seed so neighbouring houses do not match.
    #[must_use]
    pub fn roof_kind(&self, desert: bool) -> HouseRoofKind {
        if desert || !self.kind.varies_roof() {
            return HouseRoofKind::Gable;
        }
        match (self.seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) % 5 {
            0 | 1 => HouseRoofKind::Gable,
            2 => HouseRoofKind::Hip,
            3 => HouseRoofKind::CrossGable,
            _ => HouseRoofKind::Gable,
        }
    }

    /// Extra dormer windows on the eave (taverns always, others by seed).
    #[must_use]
    pub fn has_dormers(&self, desert: bool) -> bool {
        if desert {
            return false;
        }
        if self.kind == BuildingKind::Tavern {
            return true;
        }
        matches!(
            self.kind,
            BuildingKind::Townhouse | BuildingKind::Timber | BuildingKind::Cottage
        ) && (self.seed % 5 == 4 || self.roof_kind(false) == HouseRoofKind::CrossGable)
    }
}
