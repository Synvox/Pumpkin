//! Seeded wave-function collapse for timber-frame facades and whole buildings.
//!
//! Facade tiles are 1×1 wall cells. Building tiles are 1×1 column modules with
//! wall sockets on each cardinal face. Tie-break is lowest tile id so a failed
//! entropy pick is deterministic. The building solver backtracks, then restarts
//! on contradiction, and falls back to a valid template at a hard iteration cap.

use std::sync::OnceLock;

use crate::geom::{Dir, Rect};
use crate::rng::TownRng;

/// A facade tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tile {
    pub id: u8,
    /// Left / right / down / up edge keys. Matching keys may touch.
    pub edges: [u8; 4],
    /// Ground-floor only.
    pub ground_only: bool,
    /// Not on the ground floor.
    pub upper_only: bool,
}

/// Tile set used for timber-frame houses (~36 tiles).
#[must_use]
pub fn timber_tiles() -> Vec<Tile> {
    // Edge keys: 0 plaster, 1 beam, 2 window, 3 door, 4 post
    const P: u8 = 0;
    const B: u8 = 1;
    const W: u8 = 2;
    const D: u8 = 3;
    const O: u8 = 4;
    let mut tiles = Vec::new();
    let mut add = |id: u8, l: u8, r: u8, d: u8, u: u8, ground: bool, upper: bool| {
        tiles.push(Tile {
            id,
            edges: [l, r, d, u],
            ground_only: ground,
            upper_only: upper,
        });
    };
    // plaster field
    add(0, P, P, P, P, false, false);
    add(1, P, P, P, P, false, false);
    add(2, P, P, B, P, false, false);
    add(3, P, P, P, B, false, false);
    // vertical beams
    add(4, P, B, B, B, false, false);
    add(5, B, P, B, B, false, false);
    add(6, B, B, B, B, false, false);
    add(7, P, B, P, P, false, false);
    add(8, B, P, P, P, false, false);
    // horizontal beams
    add(9, B, B, P, P, false, false);
    add(10, B, B, B, P, false, false);
    add(11, B, B, P, B, false, false);
    // cross
    add(12, B, B, B, B, false, false);
    add(13, P, B, B, P, false, false);
    add(14, B, P, B, P, false, false);
    // windows
    add(15, P, P, P, P, false, false);
    add(16, P, P, B, P, false, true);
    add(17, P, B, P, P, false, true);
    add(18, B, P, P, P, false, true);
    add(19, P, P, P, B, false, true);
    add(20, W, P, P, P, false, true);
    add(21, P, W, P, P, false, true);
    // doors (ground)
    add(22, P, P, D, P, true, false);
    add(23, P, D, D, P, true, false);
    add(24, D, P, D, P, true, false);
    add(25, P, P, P, D, true, false);
    // posts / corners
    add(26, O, P, B, B, false, false);
    add(27, P, O, B, B, false, false);
    add(28, O, O, B, B, false, false);
    add(29, B, B, O, P, false, false);
    // wattle / brick infill
    add(30, P, P, P, P, false, false);
    add(31, P, P, B, B, false, false);
    add(32, B, P, P, B, false, false);
    add(33, P, B, P, B, false, false);
    // shutters
    add(34, P, P, P, P, false, true);
    add(35, P, P, B, P, false, true);
    tiles
}

const LEFT: usize = 0;
const RIGHT: usize = 1;
const DOWN: usize = 2;
const UP: usize = 3;

fn compatible(a: &Tile, b: &Tile, dir: usize) -> bool {
    match dir {
        LEFT => a.edges[LEFT] == b.edges[RIGHT],
        RIGHT => a.edges[RIGHT] == b.edges[LEFT],
        DOWN => a.edges[DOWN] == b.edges[UP],
        UP => a.edges[UP] == b.edges[DOWN],
        _ => false,
    }
}

fn allowed_at(tile: &Tile, y: usize) -> bool {
    if tile.ground_only && y != 0 {
        return false;
    }
    if tile.upper_only && y == 0 {
        return false;
    }
    true
}

/// Collapses a `width × height` facade. `door_x` pins a door on the ground row.
#[must_use]
pub fn collapse_facade(
    rng: &mut TownRng,
    width: usize,
    height: usize,
    door_x: Option<usize>,
) -> Vec<u8> {
    collapse_facade_themed(rng, width, height, door_x, WfcTheme::Timber)
}

/// Collapses a facade from a biome theme's tile set and adjacency rules.
#[must_use]
pub fn collapse_facade_themed(
    rng: &mut TownRng,
    width: usize,
    height: usize,
    door_x: Option<usize>,
    theme: WfcTheme,
) -> Vec<u8> {
    let tiles = facade_tiles(theme);
    for _ in 0..4 {
        if let Some(grid) = try_collapse(rng, &tiles, width, height, door_x) {
            return grid;
        }
    }
    fallback_facade(width, height, door_x)
}

/// Facade tiles for a biome theme. Edge keys differ so adjacency is not a
/// material swap of the timber set.
#[must_use]
pub fn facade_tiles(theme: WfcTheme) -> Vec<Tile> {
    match theme {
        WfcTheme::Timber => timber_tiles(),
        WfcTheme::Nordic => nordic_tiles(),
        WfcTheme::Moorish => moorish_tiles(),
        WfcTheme::Stilt => stilt_tiles(),
    }
}

fn nordic_tiles() -> Vec<Tile> {
    // Edge keys: 0 stave, 1 turf beam, 2 slit window, 3 door, 4 dragon post
    const S: u8 = 0;
    const T: u8 = 1;
    const W: u8 = 2;
    const D: u8 = 3;
    const P: u8 = 4;
    let mut tiles = Vec::new();
    let mut add = |id: u8, l: u8, r: u8, d: u8, u: u8, ground: bool, upper: bool| {
        tiles.push(Tile {
            id,
            edges: [l, r, d, u],
            ground_only: ground,
            upper_only: upper,
        });
    };
    add(0, S, S, S, S, false, false);
    add(1, S, S, T, S, false, false);
    add(2, S, S, S, T, false, false);
    add(3, T, T, S, S, false, false);
    add(4, S, T, T, T, false, false);
    add(5, T, S, T, T, false, false);
    add(6, T, T, T, T, false, false);
    add(7, P, S, T, T, false, false);
    add(8, S, P, T, T, false, false);
    add(9, P, P, T, T, false, false);
    add(10, T, T, P, S, false, false);
    add(11, T, T, S, P, false, false);
    add(12, S, S, T, T, false, false);
    add(13, S, T, S, T, false, false);
    add(14, T, S, S, T, false, false);
    add(15, S, S, S, S, false, true);
    add(16, S, S, T, S, false, true);
    add(17, S, T, S, S, false, true);
    add(18, T, S, S, S, false, true);
    add(19, W, S, S, S, false, true);
    add(20, S, W, S, S, false, true);
    add(21, S, S, W, S, false, true);
    add(22, S, S, D, S, true, false);
    add(23, S, D, D, S, true, false);
    add(24, D, S, D, S, true, false);
    add(25, S, S, S, D, true, false);
    add(26, P, S, S, S, false, false);
    add(27, S, P, S, S, false, false);
    add(28, P, P, S, S, false, false);
    add(29, S, S, P, P, false, false);
    add(30, T, S, T, S, false, false);
    add(31, S, T, S, T, false, false);
    add(32, T, T, S, T, false, false);
    add(33, T, S, T, T, false, false);
    add(34, S, S, S, T, false, true);
    add(35, S, S, T, S, false, true);
    tiles
}

fn moorish_tiles() -> Vec<Tile> {
    // Edge keys: 0 plaster, 1 arch, 2 lattice, 3 door, 4 terracotta band
    const P: u8 = 0;
    const A: u8 = 1;
    const L: u8 = 2;
    const D: u8 = 3;
    const B: u8 = 4;
    let mut tiles = Vec::new();
    let mut add = |id: u8, l: u8, r: u8, d: u8, u: u8, ground: bool, upper: bool| {
        tiles.push(Tile {
            id,
            edges: [l, r, d, u],
            ground_only: ground,
            upper_only: upper,
        });
    };
    add(0, P, P, P, P, false, false);
    add(1, P, P, B, P, false, false);
    add(2, P, P, P, B, false, false);
    add(3, B, B, P, P, false, false);
    add(4, A, A, P, P, false, false);
    add(5, A, P, P, P, false, false);
    add(6, P, A, P, P, false, false);
    add(7, A, A, B, P, false, false);
    add(8, A, A, P, B, false, false);
    add(9, B, B, A, A, false, false);
    add(10, P, B, A, A, false, false);
    add(11, B, P, A, A, false, false);
    add(12, B, B, B, B, false, false);
    add(13, P, P, A, P, false, false);
    add(14, P, P, P, A, false, false);
    add(15, P, P, P, P, false, true);
    add(16, L, P, P, P, false, true);
    add(17, P, L, P, P, false, true);
    add(18, L, L, P, P, false, true);
    add(19, P, P, L, P, false, true);
    add(20, P, P, P, L, false, true);
    add(21, L, P, B, P, false, true);
    add(22, P, P, D, P, true, false);
    add(23, P, D, D, P, true, false);
    add(24, D, P, D, P, true, false);
    add(25, A, A, D, P, true, false);
    add(26, B, P, P, P, false, false);
    add(27, P, B, P, P, false, false);
    add(28, B, B, P, P, false, false);
    add(29, P, P, B, B, false, false);
    add(30, P, P, P, P, false, false);
    add(31, P, P, B, B, false, false);
    add(32, B, P, P, B, false, false);
    add(33, P, B, P, B, false, false);
    add(34, L, P, P, P, false, true);
    add(35, P, L, B, P, false, true);
    tiles
}

fn stilt_tiles() -> Vec<Tile> {
    // Edge keys: 0 board, 1 post, 2 shutter, 3 door, 4 rail
    const B: u8 = 0;
    const P: u8 = 1;
    const S: u8 = 2;
    const D: u8 = 3;
    const R: u8 = 4;
    let mut tiles = Vec::new();
    let mut add = |id: u8, l: u8, r: u8, d: u8, u: u8, ground: bool, upper: bool| {
        tiles.push(Tile {
            id,
            edges: [l, r, d, u],
            ground_only: ground,
            upper_only: upper,
        });
    };
    add(0, B, B, B, B, false, false);
    add(1, B, B, P, B, false, false);
    add(2, B, B, B, P, false, false);
    add(3, P, P, B, B, false, false);
    add(4, P, B, P, P, false, false);
    add(5, B, P, P, P, false, false);
    add(6, P, P, P, P, false, false);
    add(7, R, B, P, P, false, false);
    add(8, B, R, P, P, false, false);
    add(9, R, R, P, P, false, false);
    add(10, P, P, R, B, false, false);
    add(11, P, P, B, R, false, false);
    add(12, B, B, P, P, false, false);
    add(13, B, P, B, P, false, false);
    add(14, P, B, B, P, false, false);
    add(15, B, B, B, B, false, true);
    add(16, S, B, B, B, false, true);
    add(17, B, S, B, B, false, true);
    add(18, S, S, B, B, false, true);
    add(19, B, B, S, B, false, true);
    add(20, B, B, B, S, false, true);
    add(21, B, B, P, S, false, true);
    add(22, B, B, D, B, true, false);
    add(23, B, D, D, B, true, false);
    add(24, D, B, D, B, true, false);
    add(25, P, P, D, B, true, false);
    add(26, P, B, B, B, false, false);
    add(27, B, P, B, B, false, false);
    add(28, P, P, B, B, false, false);
    add(29, B, B, P, P, false, false);
    add(30, B, B, B, B, false, false);
    add(31, B, B, P, P, false, false);
    add(32, P, B, B, P, false, false);
    add(33, B, P, B, P, false, false);
    add(34, S, B, B, B, false, true);
    add(35, B, S, P, B, false, true);
    tiles
}

fn fallback_facade(width: usize, height: usize, door_x: Option<usize>) -> Vec<u8> {
    let mut grid = vec![0u8; width * height];
    for y in 0..height {
        for x in 0..width {
            let i = y * width + x;
            if y == 0 && door_x == Some(x) {
                grid[i] = 22;
            } else if x == 0 || x + 1 == width {
                grid[i] = 6;
            } else if y == height.saturating_sub(1) {
                grid[i] = 11;
            } else if (x + y) % 3 == 0 && y > 0 {
                grid[i] = 16;
            } else {
                grid[i] = 0;
            }
        }
    }
    grid
}

fn try_collapse(
    rng: &mut TownRng,
    tiles: &[Tile],
    width: usize,
    height: usize,
    door_x: Option<usize>,
) -> Option<Vec<u8>> {
    let n = width * height;
    let mut wave: Vec<u64> = vec![(1u64 << tiles.len()) - 1; n];
    for (i, tile) in tiles.iter().enumerate() {
        for y in 0..height {
            for x in 0..width {
                if !allowed_at(tile, y) {
                    wave[y * width + x] &= !(1u64 << i);
                }
            }
        }
    }
    if let Some(dx) = door_x
        && dx < width
    {
        let mut mask = 0u64;
        for (i, tile) in tiles.iter().enumerate() {
            if tile.id == 22 || tile.id == 23 || tile.id == 24 {
                mask |= 1u64 << i;
            }
        }
        wave[dx] = mask;
    }

    let mut collapsed = vec![None; n];
    for _ in 0..n {
        let Some(cell) = pick_cell(&wave, &collapsed, rng) else {
            break;
        };
        let options = bits(&wave[cell]);
        if options.is_empty() {
            return None;
        }
        let choice = *rng.choose(&options)?;
        collapsed[cell] = Some(choice);
        wave[cell] = 1u64 << choice;
        if !propagate(&mut wave, tiles, width, height, cell) {
            return None;
        }
    }
    if collapsed.iter().any(Option::is_none) {
        return None;
    }
    Some(
        collapsed
            .iter()
            .map(|id| tiles[id.unwrap_or(0)].id)
            .collect(),
    )
}

fn pick_cell(wave: &[u64], collapsed: &[Option<usize>], rng: &mut TownRng) -> Option<usize> {
    let mut best_entropy = u32::MAX;
    let mut candidates = Vec::new();
    for (i, mask) in wave.iter().enumerate() {
        if collapsed[i].is_some() {
            continue;
        }
        let e = mask.count_ones();
        if e == 0 {
            continue;
        }
        if e < best_entropy {
            best_entropy = e;
            candidates.clear();
            candidates.push(i);
        } else if e == best_entropy {
            candidates.push(i);
        }
    }
    if candidates.is_empty() {
        return None;
    }
    // Fixed tie-break: lowest index first, then a seeded shuffle of equals.
    candidates.sort_unstable();
    if candidates.len() == 1 {
        return candidates.first().copied();
    }
    rng.choose(&candidates).copied()
}

fn bits(mask: &u64) -> Vec<usize> {
    let mut out = Vec::new();
    for i in 0..64 {
        if mask & (1u64 << i) != 0 {
            out.push(i);
        }
    }
    out
}

fn propagate(wave: &mut [u64], tiles: &[Tile], width: usize, height: usize, start: usize) -> bool {
    let mut stack = vec![start];
    let dirs = [
        (LEFT, -1i32, 0i32),
        (RIGHT, 1, 0),
        (DOWN, 0, -1),
        (UP, 0, 1),
    ];
    while let Some(cell) = stack.pop() {
        let x = cell % width;
        let y = cell / width;
        for &(dir, dx, dy) in &dirs {
            let nx = x as i32 + dx;
            let ny = y as i32 + dy;
            if nx < 0 || ny < 0 || nx >= width as i32 || ny >= height as i32 {
                continue;
            }
            let nidx = ny as usize * width + nx as usize;
            let before = wave[nidx];
            let mut next = 0u64;
            for ni in bits(&before) {
                let nt = &tiles[ni];
                let ok = bits(&wave[cell])
                    .iter()
                    .any(|&ci| compatible(&tiles[ci], nt, dir));
                if ok {
                    next |= 1u64 << ni;
                }
            }
            if next == 0 {
                return false;
            }
            if next != before {
                wave[nidx] = next;
                stack.push(nidx);
            }
        }
    }
    true
}

/// Interprets a WFC tile as a wall block class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WallPart {
    Plaster,
    Beam,
    Window,
    Door,
    Post,
    Shutter,
}

/// Maps a collapsed tile id to a wall part.
#[must_use]
pub fn wall_part(id: u8) -> WallPart {
    wall_part_for(WfcTheme::Timber, id)
}

/// Maps a collapsed tile id using a biome theme's facade rules.
#[must_use]
pub fn wall_part_for(theme: WfcTheme, id: u8) -> WallPart {
    match theme {
        WfcTheme::Timber => match id {
            4..=14 | 29 | 32 | 33 => WallPart::Beam,
            15..=21 => WallPart::Window,
            22..=25 => WallPart::Door,
            26..=28 => WallPart::Post,
            34 | 35 => WallPart::Shutter,
            _ => WallPart::Plaster,
        },
        WfcTheme::Nordic => match id {
            4..=14 | 26..=29 => WallPart::Post,
            15..=19 => WallPart::Window,
            22..=25 => WallPart::Door,
            30..=33 => WallPart::Beam,
            34 | 35 => WallPart::Shutter,
            _ => WallPart::Beam,
        },
        WfcTheme::Moorish => match id {
            4..=8 => WallPart::Beam,
            9..=14 => WallPart::Post,
            15..=21 => WallPart::Window,
            22..=25 => WallPart::Door,
            26..=29 => WallPart::Shutter,
            _ => WallPart::Plaster,
        },
        WfcTheme::Stilt => match id {
            4..=14 | 26..=29 => WallPart::Post,
            15..=21 => WallPart::Window,
            22..=25 => WallPart::Door,
            34 | 35 => WallPart::Shutter,
            _ => WallPart::Plaster,
        },
    }
}

/// Biome town theme. Each has its own WFC module palette and adjacency keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WfcTheme {
    /// Temperate timber-frame (plains / forest).
    Timber,
    /// Snowy / taiga stave-and-log longhouses.
    Nordic,
    /// Desert / savanna arcade and terracotta.
    Moorish,
    /// Swamp / mangrove houses on stilts.
    Stilt,
}

impl WfcTheme {
    /// Whether this theme uses jetty overhangs.
    #[must_use]
    pub const fn allows_jetties(self) -> bool {
        matches!(self, Self::Timber)
    }

    /// Whether roofs stay flat with parapets.
    #[must_use]
    pub const fn flat_roof(self) -> bool {
        matches!(self, Self::Moorish)
    }

    /// Houses stand on posts over water or slope.
    #[must_use]
    pub const fn stilts(self) -> bool {
        matches!(self, Self::Stilt)
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Timber => "timber-frame",
            Self::Nordic => "nordic",
            Self::Moorish => "moorish",
            Self::Stilt => "stilt",
        }
    }

    /// All four settlement themes.
    pub const ALL: [Self; 4] = [Self::Timber, Self::Nordic, Self::Moorish, Self::Stilt];
}

// ---------------------------------------------------------------------------
// Whole-building column modules
// ---------------------------------------------------------------------------

/// Hard cap on observe / backtrack / propagate steps per building.
pub const WFC_MAX_ITERS: u32 = 12_000;
/// Restarts with a new salt after a full backtrack failure.
pub const WFC_MAX_RESTARTS: u32 = 8;

/// Wall-face socket labels. Matching labels may touch.
const SOCK_IN: u8 = 1;
const SOCK_WALL: u8 = 2;
const SOCK_POST: u8 = 3;
/// Nordic stave-to-stave.
const SOCK_STAVE: u8 = 4;
/// Moorish arch-to-arch.
const SOCK_ARCH: u8 = 5;
/// Stilt boardwalk post-to-rail.
const SOCK_RAIL: u8 = 6;

/// Medieval building assembled from column modules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WfcArchetype {
    Cottage,
    Longhouse,
    Townhouse,
    Workshop,
    Guildhall,
    /// Taiga smokehouse with hanging racks.
    Smokehouse,
    /// Covered desert bazaar hall, no minaret.
    Bazaar,
    /// Mangrove house on posts.
    StiltHouse,
    /// Fish stalls on a pier.
    FishMarket,
}

impl WfcArchetype {
    /// Every civilian WFC building kind.
    pub const ALL: [Self; 9] = [
        Self::Cottage,
        Self::Longhouse,
        Self::Townhouse,
        Self::Workshop,
        Self::Guildhall,
        Self::Smokehouse,
        Self::Bazaar,
        Self::StiltHouse,
        Self::FishMarket,
    ];
}

impl WfcArchetype {
    /// Storeys above the foundation.
    #[must_use]
    pub const fn stories(self) -> i32 {
        match self {
            Self::Cottage
            | Self::Longhouse
            | Self::Workshop
            | Self::Smokehouse
            | Self::StiltHouse
            | Self::FishMarket => 1,
            Self::Townhouse => 3,
            Self::Guildhall | Self::Bazaar => 2,
        }
    }

    /// Wall height above the floor, matching civilian lots of the same kind.
    #[must_use]
    pub const fn wall_h(self) -> i32 {
        match self {
            Self::Cottage | Self::Smokehouse | Self::FishMarket => 5,
            Self::Longhouse | Self::StiltHouse => 6,
            Self::Workshop => 8,
            Self::Townhouse => 13,
            Self::Guildhall | Self::Bazaar => 16,
        }
    }

    /// Typical footprint used by standalone tests.
    #[must_use]
    pub const fn size(self) -> (i32, i32) {
        match self {
            Self::Cottage => (8, 7),
            Self::Longhouse => (18, 8),
            Self::Townhouse => (9, 8),
            Self::Workshop => (11, 9),
            Self::Guildhall => (14, 12),
            Self::Smokehouse => (8, 7),
            Self::Bazaar => (16, 12),
            Self::StiltHouse => (10, 8),
            Self::FishMarket => (9, 7),
        }
    }

    /// Jetty overhangs on the eave ring.
    #[must_use]
    pub const fn jetties(self) -> bool {
        matches!(self, Self::Townhouse | Self::Guildhall | Self::Bazaar)
    }

    /// Dormers on eave window bays.
    #[must_use]
    pub const fn dormers(self) -> bool {
        matches!(
            self,
            Self::Townhouse | Self::Guildhall | Self::Cottage | Self::Bazaar
        )
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Cottage => "cottage",
            Self::Longhouse => "longhouse",
            Self::Townhouse => "townhouse",
            Self::Workshop => "workshop",
            Self::Guildhall => "guildhall",
            Self::Smokehouse => "smokehouse",
            Self::Bazaar => "bazaar",
            Self::StiltHouse => "stilt house",
            Self::FishMarket => "fish market",
        }
    }
}

/// Role of a 1×1 column module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModuleRole {
    Corner,
    WallPlaster,
    WallBeam,
    WallWindow,
    WallShutter,
    WallDoor,
    WallJetty,
    GableEnd,
    Chimney,
    WorkshopDoor,
    GuildWindow,
    PlinthBay,
    WallArch,
    WallLattice,
    WallStave,
    StiltPost,
    Interior,
    Bed,
    Table,
    Storage,
    Light,
    Stair,
    Hearth,
}

impl ModuleRole {
    #[must_use]
    pub const fn is_window(self) -> bool {
        matches!(
            self,
            Self::WallWindow
                | Self::WallShutter
                | Self::GuildWindow
                | Self::WallJetty
                | Self::WallLattice
        )
    }

    #[must_use]
    pub const fn is_door(self) -> bool {
        matches!(self, Self::WallDoor | Self::WorkshopDoor)
    }

    #[must_use]
    pub const fn is_post(self) -> bool {
        matches!(self, Self::Corner | Self::GableEnd | Self::StiltPost)
    }

    #[must_use]
    pub const fn is_beam(self) -> bool {
        matches!(
            self,
            Self::WallBeam | Self::WallJetty | Self::PlinthBay | Self::WallStave | Self::WallArch
        )
    }

    #[must_use]
    pub const fn is_chimney(self) -> bool {
        matches!(self, Self::Chimney)
    }

    #[must_use]
    pub const fn is_jetty(self) -> bool {
        matches!(self, Self::WallJetty)
    }

    #[must_use]
    pub const fn is_stair(self) -> bool {
        matches!(self, Self::Stair)
    }

    #[must_use]
    pub const fn is_shutter(self) -> bool {
        matches!(self, Self::WallShutter)
    }

    #[must_use]
    pub const fn is_interior(self) -> bool {
        matches!(
            self,
            Self::Interior
                | Self::Bed
                | Self::Table
                | Self::Storage
                | Self::Light
                | Self::Stair
                | Self::Hearth
        )
    }
}

/// Roof module assigned after the wall collapse.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RoofPiece {
    Eave,
    Slope,
    Ridge,
    Gable,
    Dormer,
    Chimney,
}

/// One column module: sockets on N/E/S/W and a construction role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Module {
    pub id: u8,
    pub proto: u8,
    pub rot: u8,
    /// North, east, south, west wall sockets.
    pub walls: [u8; 4],
    pub role: ModuleRole,
    pub outward: Option<Dir>,
}

/// Footprint, height budget and pins for one building.
#[derive(Clone, Copy, Debug)]
pub struct BuildingSpec {
    pub archetype: WfcArchetype,
    pub width: usize,
    pub depth: usize,
    pub facing: Dir,
    pub pitch: u8,
    pub stories: u8,
    pub height_budget: u8,
    pub theme: WfcTheme,
}

impl BuildingSpec {
    /// Spec for an archetype that must fit in `rect`.
    #[must_use]
    pub fn for_rect(archetype: WfcArchetype, rect: Rect, facing: Dir, pitch: u8) -> Self {
        Self::for_theme(archetype, rect, facing, pitch, WfcTheme::Timber)
    }

    /// Spec for an archetype using a biome WFC module set.
    #[must_use]
    pub fn for_theme(
        archetype: WfcArchetype,
        rect: Rect,
        facing: Dir,
        pitch: u8,
        theme: WfcTheme,
    ) -> Self {
        let width = rect.width().max(5) as usize;
        let depth = rect.depth().max(5) as usize;
        let stories = archetype.stories().clamp(1, 3) as u8;
        let pitch = if theme.flat_roof() {
            1
        } else {
            pitch.clamp(1, 2)
        };
        let half = width.max(depth) / 2 + 1;
        let roof_rise = if theme.flat_roof() {
            2
        } else {
            half.saturating_mul(pitch as usize)
        };
        let wall = archetype.wall_h().max(0) as usize;
        let mut height_budget = (wall + roof_rise).min(28) as u8;
        let mut pitch = pitch;
        if u32::from(height_budget) < wall as u32 + 4 {
            height_budget = (wall + 4).min(28) as u8;
        }
        if u32::from(height_budget) < (wall + roof_rise) as u32 {
            pitch = 1;
        }
        Self {
            archetype,
            width,
            depth,
            facing,
            pitch,
            stories,
            height_budget,
            theme,
        }
    }
}

/// Collapsed building: one module id per footprint cell, plus roof pieces.
#[derive(Clone, Debug)]
pub struct WfcCollapse {
    pub archetype: WfcArchetype,
    pub width: u8,
    pub depth: u8,
    pub stories: u8,
    pub pitch: u8,
    pub facing: Dir,
    pub theme: WfcTheme,
    pub cells: Vec<u8>,
    pub roofs: Vec<RoofPiece>,
    pub iterations: u32,
    pub restarts: u32,
    pub fallback: bool,
}

impl WfcCollapse {
    #[must_use]
    pub fn at(&self, lx: usize, lz: usize) -> Option<&'static Module> {
        let w = self.width as usize;
        let i = lz.checked_mul(w)?.checked_add(lx)?;
        let id = *self.cells.get(i)?;
        library_for(self.theme).get(id as usize)
    }

    #[must_use]
    pub fn role_at(&self, x: i32, z: i32, rect: Rect) -> Option<ModuleRole> {
        let lx = (x - rect.min_x) as usize;
        let lz = (z - rect.min_z) as usize;
        self.at(lx, lz).map(|m| m.role)
    }

    #[must_use]
    pub fn roof_at(&self, x: i32, z: i32, rect: Rect) -> RoofPiece {
        let lx = (x - rect.min_x) as usize;
        let lz = (z - rect.min_z) as usize;
        let w = self.width as usize;
        let i = lz.saturating_mul(w).saturating_add(lx);
        self.roofs.get(i).copied().unwrap_or(RoofPiece::Slope)
    }

    #[must_use]
    pub fn door_local(&self) -> Option<(usize, usize)> {
        let w = self.width as usize;
        for (i, id) in self.cells.iter().enumerate() {
            if library_for(self.theme)
                .get(*id as usize)
                .is_some_and(|m| m.role.is_door())
            {
                return Some((i % w, i / w));
            }
        }
        None
    }
}

/// The medieval column-module library (wall bays, roofs live as [`RoofPiece`]).
#[must_use]
pub fn building_modules() -> &'static [Module] {
    library_for(WfcTheme::Timber)
}

/// Module palette for a biome theme. Adjacency sockets differ per theme.
#[must_use]
pub fn building_modules_themed(theme: WfcTheme) -> &'static [Module] {
    library_for(theme)
}

fn library_for(theme: WfcTheme) -> &'static [Module] {
    match theme {
        WfcTheme::Timber => {
            static LIB: OnceLock<Vec<Module>> = OnceLock::new();
            LIB.get_or_init(|| build_library_theme(WfcTheme::Timber))
        }
        WfcTheme::Nordic => {
            static LIB: OnceLock<Vec<Module>> = OnceLock::new();
            LIB.get_or_init(|| build_library_theme(WfcTheme::Nordic))
        }
        WfcTheme::Moorish => {
            static LIB: OnceLock<Vec<Module>> = OnceLock::new();
            LIB.get_or_init(|| build_library_theme(WfcTheme::Moorish))
        }
        WfcTheme::Stilt => {
            static LIB: OnceLock<Vec<Module>> = OnceLock::new();
            LIB.get_or_init(|| build_library_theme(WfcTheme::Stilt))
        }
    }
}

fn along_sock(theme: WfcTheme) -> u8 {
    match theme {
        WfcTheme::Timber => SOCK_WALL,
        WfcTheme::Nordic => SOCK_STAVE,
        WfcTheme::Moorish => SOCK_ARCH,
        WfcTheme::Stilt => SOCK_RAIL,
    }
}

fn build_library_theme(theme: WfcTheme) -> Vec<Module> {
    let along = along_sock(theme);
    let mut tiles = Vec::new();
    // Corner post: outers north+west are posts, inners follow the theme wall key.
    push_rotated(
        &mut tiles,
        0,
        ModuleRole::Corner,
        [SOCK_POST, along, along, SOCK_POST],
        None,
        4,
    );
    push_rotated(
        &mut tiles,
        1,
        ModuleRole::WallPlaster,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        2,
        ModuleRole::WallBeam,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        3,
        ModuleRole::WallWindow,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        4,
        ModuleRole::WallShutter,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        5,
        ModuleRole::WallDoor,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    if theme.allows_jetties() {
        push_rotated(
            &mut tiles,
            6,
            ModuleRole::WallJetty,
            [along, along, SOCK_IN, along],
            Some(Dir::North),
            4,
        );
    }
    push_rotated(
        &mut tiles,
        7,
        ModuleRole::GableEnd,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        8,
        ModuleRole::Chimney,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        9,
        ModuleRole::WorkshopDoor,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        10,
        ModuleRole::GuildWindow,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    push_rotated(
        &mut tiles,
        11,
        ModuleRole::PlinthBay,
        [along, along, SOCK_IN, along],
        Some(Dir::North),
        4,
    );
    match theme {
        WfcTheme::Nordic => {
            push_rotated(
                &mut tiles,
                19,
                ModuleRole::WallStave,
                [along, along, SOCK_IN, along],
                Some(Dir::North),
                4,
            );
        }
        WfcTheme::Moorish => {
            push_rotated(
                &mut tiles,
                19,
                ModuleRole::WallArch,
                [along, along, SOCK_IN, along],
                Some(Dir::North),
                4,
            );
            push_rotated(
                &mut tiles,
                20,
                ModuleRole::WallLattice,
                [along, along, SOCK_IN, along],
                Some(Dir::North),
                4,
            );
        }
        WfcTheme::Stilt => {
            push_rotated(
                &mut tiles,
                19,
                ModuleRole::StiltPost,
                [along, along, SOCK_IN, along],
                Some(Dir::North),
                4,
            );
        }
        WfcTheme::Timber => {}
    }
    push_one(
        &mut tiles,
        12,
        ModuleRole::Interior,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
    );
    push_one(
        &mut tiles,
        13,
        ModuleRole::Bed,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
    );
    push_one(
        &mut tiles,
        14,
        ModuleRole::Table,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
    );
    push_one(
        &mut tiles,
        15,
        ModuleRole::Storage,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
    );
    push_one(
        &mut tiles,
        16,
        ModuleRole::Light,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
    );
    push_one(
        &mut tiles,
        17,
        ModuleRole::Hearth,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
    );
    push_rotated(
        &mut tiles,
        18,
        ModuleRole::Stair,
        [SOCK_IN, SOCK_IN, SOCK_IN, SOCK_IN],
        None,
        4,
    );
    debug_assert!(tiles.len() <= 64);
    tiles
}

fn push_one(
    tiles: &mut Vec<Module>,
    proto: u8,
    role: ModuleRole,
    walls: [u8; 4],
    outward: Option<Dir>,
) {
    let id = tiles.len() as u8;
    tiles.push(Module {
        id,
        proto,
        rot: 0,
        walls,
        role,
        outward,
    });
}

fn push_rotated(
    tiles: &mut Vec<Module>,
    proto: u8,
    role: ModuleRole,
    walls: [u8; 4],
    outward: Option<Dir>,
    rotations: u8,
) {
    for rot in 0..rotations {
        let id = tiles.len() as u8;
        tiles.push(Module {
            id,
            proto,
            rot,
            walls: rotate_sockets(walls, rot),
            role,
            outward: outward.map(|dir| rotate_dir(dir, rot)),
        });
    }
}

fn rotate_sockets(sockets: [u8; 4], rot: u8) -> [u8; 4] {
    let r = (rot % 4) as usize;
    [
        sockets[(4 - r) % 4],
        sockets[(5 - r) % 4],
        sockets[(6 - r) % 4],
        sockets[(7 - r) % 4],
    ]
}

fn rotate_dir(dir: Dir, rot: u8) -> Dir {
    let i = match dir {
        Dir::North => 0,
        Dir::East => 1,
        Dir::South => 2,
        Dir::West => 3,
    };
    Dir::ALL[(i + rot as usize) % 4]
}

fn module_corner(module: &Module) -> Option<u8> {
    if module.role != ModuleRole::Corner {
        return None;
    }
    let n = module.walls[0] == SOCK_POST;
    let e = module.walls[1] == SOCK_POST;
    let s = module.walls[2] == SOCK_POST;
    let w = module.walls[3] == SOCK_POST;
    match (n, e, s, w) {
        (true, false, false, true) => Some(0),
        (true, true, false, false) => Some(1),
        (false, true, true, false) => Some(2),
        (false, false, true, true) => Some(3),
        _ => None,
    }
}

fn wall_compatible(a: &Module, b: &Module, dir: usize) -> bool {
    let opp = dir ^ 2;
    a.walls[dir] == b.walls[opp]
}

#[derive(Clone, Copy)]
struct CellFilter {
    corner: Option<u8>,
    outward: Option<Dir>,
    door: bool,
    chimney: bool,
    interior: bool,
    pin: Option<ModuleRole>,
    jetty_ok: bool,
    gable_end: bool,
    workshop: bool,
    guild: bool,
}

fn corner_index(x: usize, z: usize, w: usize, d: usize) -> Option<u8> {
    let west = x == 0;
    let east = x + 1 == w;
    let north = z == 0;
    let south = z + 1 == d;
    match (north, east, south, west) {
        (true, false, false, true) => Some(0),
        (true, true, false, false) => Some(1),
        (false, true, true, false) => Some(2),
        (false, false, true, true) => Some(3),
        _ => None,
    }
}

fn edge_outward(x: usize, z: usize, w: usize, d: usize) -> Option<Dir> {
    if z == 0 && x != 0 && x + 1 != w {
        return Some(Dir::North);
    }
    if x + 1 == w && z != 0 && z + 1 != d {
        return Some(Dir::East);
    }
    if z + 1 == d && x != 0 && x + 1 != w {
        return Some(Dir::South);
    }
    if x == 0 && z != 0 && z + 1 != d {
        return Some(Dir::West);
    }
    None
}

fn door_cell(spec: &BuildingSpec) -> (usize, usize) {
    let w = spec.width;
    let d = spec.depth;
    match spec.facing {
        Dir::North => (w / 2, 0),
        Dir::South => (w / 2, d - 1),
        Dir::West => (0, d / 2),
        Dir::East => (w - 1, d / 2),
    }
}

fn chimney_cell(spec: &BuildingSpec) -> (usize, usize) {
    let w = spec.width;
    let d = spec.depth;
    let (x, z) = match spec.facing {
        Dir::North => (w / 2, d - 1),
        Dir::South => (w / 2, 0),
        Dir::West => (w - 1, d / 2),
        Dir::East => (0, d / 2),
    };
    if corner_index(x, z, w, d).is_some() {
        let x = x.clamp(1, w.saturating_sub(2));
        let z = z.clamp(1, d.saturating_sub(2));
        return (x, z);
    }
    (x, z)
}

fn gable_along_x(spec: &BuildingSpec) -> bool {
    spec.width >= spec.depth
}

fn is_gable_end_cell(spec: &BuildingSpec, x: usize, z: usize) -> bool {
    if gable_along_x(spec) {
        x == 0 || x + 1 == spec.width
    } else {
        z == 0 || z + 1 == spec.depth
    }
}

fn interior_pins(spec: &BuildingSpec) -> [(usize, usize, ModuleRole); 5] {
    let w = spec.width;
    let d = spec.depth;
    let max_x = w.saturating_sub(2).max(1);
    let max_z = d.saturating_sub(2).max(1);
    let clamp = |x: usize, z: usize| (x.clamp(1, max_x), z.clamp(1, max_z));
    let cx = w / 2;
    let cz = d / 2;
    let (bx, bz) = match spec.facing {
        Dir::North => (cx, d.saturating_sub(2).max(1)),
        Dir::South => (cx, 1),
        Dir::West => (w.saturating_sub(2).max(1), cz),
        Dir::East => (1, cz),
    };
    let (sx, sz) = match spec.facing {
        Dir::North | Dir::South => (bx.saturating_add(1).min(max_x), bz),
        Dir::East | Dir::West => (bx, bz.saturating_add(1).min(max_z)),
    };
    let (dx, dz) = door_cell(spec);
    let (lx, lz) = match spec.facing {
        Dir::North => (dx, 1),
        Dir::South => (dx, d.saturating_sub(2).max(1)),
        Dir::West => (1, dz),
        Dir::East => (w.saturating_sub(2).max(1), dz),
    };
    let (tx, tz) = match spec.facing {
        Dir::North => (1, 1),
        Dir::South => (1, d.saturating_sub(2).max(1)),
        Dir::West => (1, 1),
        Dir::East => (w.saturating_sub(2).max(1), 1),
    };
    let mut cells = [
        clamp(cx, cz),
        clamp(bx, bz),
        clamp(sx, sz),
        clamp(lx, lz),
        clamp(tx, tz),
    ];
    for i in 1..5 {
        let mut guard = 0;
        while cells[..i].contains(&cells[i]) && guard < 24 {
            let (x, z) = cells[i];
            let next = clamp(x + 1, z);
            cells[i] = if next == (x, z) {
                clamp(x, z + 1)
            } else {
                next
            };
            guard += 1;
        }
    }
    [
        (cells[0].0, cells[0].1, ModuleRole::Table),
        (cells[1].0, cells[1].1, ModuleRole::Bed),
        (cells[2].0, cells[2].1, ModuleRole::Storage),
        (cells[3].0, cells[3].1, ModuleRole::Light),
        (cells[4].0, cells[4].1, ModuleRole::Stair),
    ]
}

fn classify(spec: &BuildingSpec, x: usize, z: usize) -> CellFilter {
    let w = spec.width;
    let d = spec.depth;
    let workshop = matches!(
        spec.archetype,
        WfcArchetype::Workshop | WfcArchetype::Smokehouse | WfcArchetype::FishMarket
    );
    let guild = matches!(
        spec.archetype,
        WfcArchetype::Guildhall | WfcArchetype::Bazaar
    );
    let jetty_ok = spec.theme.allows_jetties() && spec.archetype.jetties() && spec.stories >= 2;
    if let Some(corner) = corner_index(x, z, w, d) {
        return CellFilter {
            corner: Some(corner),
            outward: None,
            door: false,
            chimney: false,
            interior: false,
            pin: None,
            jetty_ok,
            gable_end: is_gable_end_cell(spec, x, z),
            workshop,
            guild,
        };
    }
    let door = door_cell(spec) == (x, z);
    let chimney = chimney_cell(spec) == (x, z) && !door;
    if let Some(outward) = edge_outward(x, z, w, d) {
        return CellFilter {
            corner: None,
            outward: Some(outward),
            door,
            chimney,
            interior: false,
            pin: None,
            jetty_ok: jetty_ok && !is_gable_end_cell(spec, x, z),
            gable_end: is_gable_end_cell(spec, x, z),
            workshop,
            guild,
        };
    }
    let mut pin = None;
    for &(px, pz, role) in &interior_pins(spec) {
        if px == x && pz == z {
            if role == ModuleRole::Stair && spec.stories < 2 {
                pin = Some(ModuleRole::Hearth);
            } else {
                pin = Some(role);
            }
            break;
        }
    }
    CellFilter {
        corner: None,
        outward: None,
        door: false,
        chimney: false,
        interior: true,
        pin,
        jetty_ok: false,
        gable_end: false,
        workshop,
        guild,
    }
}

fn module_allowed(module: &Module, filter: &CellFilter) -> bool {
    if filter.interior {
        if !module.role.is_interior() {
            return false;
        }
        return filter.pin.is_none_or(|pin| module.role == pin);
    }
    if let Some(corner) = filter.corner {
        return module_corner(module) == Some(corner);
    }
    if module.outward != filter.outward {
        return false;
    }
    if filter.door {
        return if filter.workshop {
            module.role == ModuleRole::WorkshopDoor || module.role == ModuleRole::WallDoor
        } else {
            module.role == ModuleRole::WallDoor
        };
    }
    if filter.chimney {
        return module.role == ModuleRole::Chimney;
    }
    if matches!(
        module.role,
        ModuleRole::Corner | ModuleRole::WallDoor | ModuleRole::WorkshopDoor | ModuleRole::Chimney
    ) || module.role.is_interior()
    {
        return false;
    }
    if module.role == ModuleRole::WallJetty && !filter.jetty_ok {
        return false;
    }
    if module.role == ModuleRole::GableEnd && !filter.gable_end {
        return false;
    }
    if module.role == ModuleRole::GuildWindow && !filter.guild {
        return false;
    }
    if module.role == ModuleRole::PlinthBay && !filter.workshop && !filter.guild {
        return false;
    }
    if module.role == ModuleRole::WallArch
        || module.role == ModuleRole::WallLattice
        || module.role == ModuleRole::WallStave
        || module.role == ModuleRole::StiltPost
    {
        return filter.outward.is_some();
    }
    true
}

fn init_wave(spec: &BuildingSpec) -> Option<Vec<u64>> {
    let lib = library_for(spec.theme);
    let n = spec.width * spec.depth;
    let mut wave = vec![0u64; n];
    for z in 0..spec.depth {
        for x in 0..spec.width {
            let filter = classify(spec, x, z);
            let mut mask = 0u64;
            for (i, module) in lib.iter().enumerate() {
                if module_allowed(module, &filter) {
                    mask |= 1u64 << i;
                }
            }
            if mask == 0 {
                return None;
            }
            wave[z * spec.width + x] = mask;
        }
    }
    Some(wave)
}

/// Collapses a building from the module library. Never stalls: falls back after
/// [`WFC_MAX_ITERS`] steps or [`WFC_MAX_RESTARTS`] restarts.
#[must_use]
pub fn collapse_building(rng: &mut TownRng, spec: BuildingSpec) -> WfcCollapse {
    let mut iterations = 0;
    let mut restarts = 0;
    for salt in 0..WFC_MAX_RESTARTS {
        restarts = salt;
        if let Some((cells, used)) = try_collapse_building(rng, &spec, &mut iterations) {
            let roofs = assign_roofs(rng, &spec, &cells);
            return WfcCollapse {
                archetype: spec.archetype,
                width: spec.width as u8,
                depth: spec.depth as u8,
                stories: spec.stories,
                pitch: spec.pitch,
                facing: spec.facing,
                theme: spec.theme,
                cells,
                roofs,
                iterations: used,
                restarts: salt,
                fallback: false,
            };
        }
        if iterations >= WFC_MAX_ITERS {
            break;
        }
    }
    let cells = fallback_building(&spec);
    let roofs = assign_roofs(rng, &spec, &cells);
    WfcCollapse {
        archetype: spec.archetype,
        width: spec.width as u8,
        depth: spec.depth as u8,
        stories: spec.stories,
        pitch: spec.pitch,
        facing: spec.facing,
        theme: spec.theme,
        cells,
        roofs,
        iterations,
        restarts,
        fallback: true,
    }
}

fn try_collapse_building(
    rng: &mut TownRng,
    spec: &BuildingSpec,
    iterations: &mut u32,
) -> Option<(Vec<u8>, u32)> {
    let lib = library_for(spec.theme);
    let width = spec.width;
    let depth = spec.depth;
    let n = width * depth;
    let mut wave = init_wave(spec)?;
    let mut collapsed: Vec<Option<usize>> = vec![None; n];
    let mut stack: Vec<(Vec<u64>, Vec<Option<usize>>, usize, Vec<usize>)> = Vec::new();
    loop {
        *iterations += 1;
        if *iterations > WFC_MAX_ITERS {
            return None;
        }
        if collapsed.iter().all(Option::is_some) {
            let cells = collapsed.iter().map(|id| lib[id.unwrap_or(0)].id).collect();
            return Some((cells, *iterations));
        }
        let Some(cell) = pick_cell(&wave, &collapsed, rng) else {
            if !backtrack(
                &mut wave,
                &mut collapsed,
                &mut stack,
                lib,
                width,
                depth,
                iterations,
            ) {
                return None;
            }
            continue;
        };
        let mut options = bits(&wave[cell]);
        if options.is_empty() {
            if !backtrack(
                &mut wave,
                &mut collapsed,
                &mut stack,
                lib,
                width,
                depth,
                iterations,
            ) {
                return None;
            }
            continue;
        }
        options.sort_unstable();
        let choice = *rng.choose(&options)?;
        let rest: Vec<usize> = options.into_iter().filter(|&id| id != choice).collect();
        stack.push((wave.clone(), collapsed.clone(), cell, rest));
        collapsed[cell] = Some(choice);
        wave[cell] = 1u64 << choice;
        if !propagate_building(&mut wave, lib, width, depth, cell)
            && !backtrack(
                &mut wave,
                &mut collapsed,
                &mut stack,
                lib,
                width,
                depth,
                iterations,
            )
        {
            return None;
        }
    }
}

fn backtrack(
    wave: &mut Vec<u64>,
    collapsed: &mut Vec<Option<usize>>,
    stack: &mut Vec<(Vec<u64>, Vec<Option<usize>>, usize, Vec<usize>)>,
    lib: &[Module],
    width: usize,
    depth: usize,
    iterations: &mut u32,
) -> bool {
    while let Some((saved_wave, saved_col, cell, mut rest)) = stack.pop() {
        *iterations += 1;
        if *iterations > WFC_MAX_ITERS {
            return false;
        }
        if rest.is_empty() {
            continue;
        }
        let next = rest.remove(0);
        wave.clone_from(&saved_wave);
        collapsed.clone_from(&saved_col);
        stack.push((saved_wave, saved_col, cell, rest));
        collapsed[cell] = Some(next);
        wave[cell] = 1u64 << next;
        if propagate_building(wave, lib, width, depth, cell) {
            return true;
        }
    }
    false
}

fn propagate_building(
    wave: &mut [u64],
    tiles: &[Module],
    width: usize,
    depth: usize,
    start: usize,
) -> bool {
    if width == 0 || depth == 0 {
        return false;
    }
    let mut stack = vec![start];
    let dirs = [(0usize, 0i32, -1i32), (1, 1, 0), (2, 0, 1), (3, -1, 0)];
    while let Some(cell) = stack.pop() {
        let x = cell % width;
        let z = cell / width;
        for &(dir, dx, dz) in &dirs {
            let nx = x as i32 + dx;
            let nz = z as i32 + dz;
            if nx < 0 || nz < 0 || nx >= width as i32 || nz >= depth as i32 {
                continue;
            }
            let nidx = nz as usize * width + nx as usize;
            let before = wave[nidx];
            let mut next = 0u64;
            for ni in bits(&before) {
                let nt = &tiles[ni];
                let ok = bits(&wave[cell])
                    .iter()
                    .any(|&ci| wall_compatible(&tiles[ci], nt, dir));
                if ok {
                    next |= 1u64 << ni;
                }
            }
            if next == 0 {
                return false;
            }
            if next != before {
                wave[nidx] = next;
                stack.push(nidx);
            }
        }
    }
    true
}

fn fallback_building(spec: &BuildingSpec) -> Vec<u8> {
    let lib = library_for(spec.theme);
    let n = spec.width * spec.depth;
    let mut grid = vec![0u8; n];
    for z in 0..spec.depth {
        for x in 0..spec.width {
            let filter = classify(spec, x, z);
            let id = lib
                .iter()
                .find(|module| module_allowed(module, &filter))
                .map_or(0, |module| module.id);
            grid[z * spec.width + x] = id;
        }
    }
    grid
}

fn assign_roofs(rng: &mut TownRng, spec: &BuildingSpec, cells: &[u8]) -> Vec<RoofPiece> {
    let w = spec.width;
    let d = spec.depth;
    let along_x = gable_along_x(spec);
    let ridge = if along_x { d / 2 } else { w / 2 };
    let mut roofs = Vec::with_capacity(w * d);
    let chimney = chimney_cell(spec);
    for z in 0..d {
        for x in 0..w {
            let edge = x == 0 || z == 0 || x + 1 == w || z + 1 == d;
            let gable = is_gable_end_cell(spec, x, z) && edge;
            let on_ridge = if along_x { z == ridge } else { x == ridge };
            let role = library_for(spec.theme)
                .get(cells[z * w + x] as usize)
                .map(|m| m.role);
            let piece = if role == Some(ModuleRole::Chimney) || (x, z) == chimney {
                RoofPiece::Chimney
            } else if gable {
                RoofPiece::Gable
            } else if edge {
                RoofPiece::Eave
            } else if on_ridge {
                RoofPiece::Ridge
            } else {
                RoofPiece::Slope
            };
            roofs.push(piece);
        }
    }
    if spec.archetype.dormers() && !spec.theme.flat_roof() {
        for z in 0..d {
            for x in 0..w {
                let i = z * w + x;
                if roofs[i] != RoofPiece::Eave {
                    continue;
                }
                if is_gable_end_cell(spec, x, z) {
                    continue;
                }
                let window = library_for(spec.theme)
                    .get(cells[i] as usize)
                    .is_some_and(|m| m.role.is_window());
                if window && rng.chance(1, 2) {
                    roofs[i] = RoofPiece::Dormer;
                }
            }
        }
    }
    roofs
}

/// Whether this civilian lot should stamp a WFC building (mix, not replace).
#[must_use]
pub fn mix_wfc(seed: u64) -> bool {
    (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 33) & 1 == 0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buildings::{BuildingKind, Lot, with_lot_theme};
    use crate::cells::CellKind;
    use crate::geom::Rect;
    use crate::height::HeightGrid;
    use crate::palette::{Palette, PaletteKind};
    use crate::plan::build_plan;
    use crate::stamp::{VolumeSink, fill_volume, stamp_wfc_preview};
    use crate::town::town_in_cell;
    use pumpkin_data::{Block, BlockState};
    use std::collections::{HashSet, VecDeque};
    use std::time::Instant;

    fn spec(arch: WfcArchetype, seed_pitch: u8) -> BuildingSpec {
        let (w, d) = arch.size();
        let rect = Rect::new(0, 0, w - 1, d - 1);
        BuildingSpec::for_rect(arch, rect, Dir::South, seed_pitch)
    }

    fn collapse(arch: WfcArchetype, seed: u64) -> WfcCollapse {
        let mut rng = TownRng::new(seed);
        collapse_building(&mut rng, spec(arch, 1))
    }

    #[test]
    fn library_has_medieval_parts() {
        let lib = building_modules();
        assert!(lib.len() >= 40, "module library too small {}", lib.len());
        assert!(
            lib.len() <= 64,
            "module library exceeds bitmask {}",
            lib.len()
        );
        let roles: HashSet<_> = lib
            .iter()
            .map(|m| std::mem::discriminant(&m.role))
            .collect();
        assert!(roles.len() >= 16, "missing module roles {}", roles.len());
        let has = |role: ModuleRole| lib.iter().any(|m| m.role == role);
        assert!(has(ModuleRole::Corner));
        assert!(has(ModuleRole::WallPlaster));
        assert!(has(ModuleRole::WallBeam));
        assert!(has(ModuleRole::WallWindow));
        assert!(has(ModuleRole::WallShutter));
        assert!(has(ModuleRole::WallDoor));
        assert!(has(ModuleRole::WallJetty));
        assert!(has(ModuleRole::GableEnd));
        assert!(has(ModuleRole::Chimney));
        assert!(has(ModuleRole::WorkshopDoor));
        assert!(has(ModuleRole::GuildWindow));
        assert!(has(ModuleRole::PlinthBay));
        assert!(has(ModuleRole::Bed));
        assert!(has(ModuleRole::Table));
        assert!(has(ModuleRole::Storage));
        assert!(has(ModuleRole::Light));
        assert!(has(ModuleRole::Stair));
        assert!(has(ModuleRole::Hearth));
    }

    #[test]
    fn themed_libraries_use_distinct_sockets() {
        let timber = library_for(WfcTheme::Timber);
        let nordic = library_for(WfcTheme::Nordic);
        let moorish = library_for(WfcTheme::Moorish);
        let stilt = library_for(WfcTheme::Stilt);
        for lib in [timber, nordic, moorish, stilt] {
            assert!(lib.len() >= 36, "theme library too small {}", lib.len());
            assert!(
                lib.len() <= 64,
                "theme library exceeds bitmask {}",
                lib.len()
            );
        }
        assert!(timber.iter().any(|m| m.role == ModuleRole::WallJetty));
        assert!(nordic.iter().any(|m| m.role == ModuleRole::WallStave));
        assert!(moorish.iter().any(|m| m.role == ModuleRole::WallArch));
        assert!(moorish.iter().any(|m| m.role == ModuleRole::WallLattice));
        assert!(stilt.iter().any(|m| m.role == ModuleRole::StiltPost));
        assert!(!nordic.iter().any(|m| m.role == ModuleRole::WallJetty));
        assert!(!moorish.iter().any(|m| m.role == ModuleRole::WallJetty));
        assert_ne!(along_sock(WfcTheme::Timber), along_sock(WfcTheme::Nordic));
        assert_ne!(along_sock(WfcTheme::Moorish), along_sock(WfcTheme::Stilt));
    }

    #[test]
    fn same_seed_same_grid() {
        for arch in WfcArchetype::ALL {
            let a = collapse(arch, 20_261_025);
            let b = collapse(arch, 20_261_025);
            assert_eq!(a.cells, b.cells, "{arch:?} cells");
            assert_eq!(a.roofs, b.roofs, "{arch:?} roofs");
            assert_eq!(a.pitch, b.pitch);
        }
    }

    #[test]
    #[expect(clippy::print_stderr, reason = "solver timing for the round report")]
    fn solver_is_bounded() {
        let mut worst = 0u32;
        let mut worst_us = 0u128;
        let mut times = Vec::new();
        for arch in WfcArchetype::ALL {
            for seed in 0..16u64 {
                let start = Instant::now();
                let built = collapse(arch, seed.wrapping_mul(17) + 3);
                let us = start.elapsed().as_micros();
                times.push(us);
                worst = worst.max(built.iterations);
                worst_us = worst_us.max(us);
                assert!(
                    built.iterations <= WFC_MAX_ITERS,
                    "{arch:?} seed {seed} iters {}",
                    built.iterations
                );
                assert!(us < 50_000, "{arch:?} seed {seed} took {us} µs (cap 50 ms)");
            }
        }
        times.sort_unstable();
        let median = times[times.len() / 2];
        eprintln!(
            "wfc solver n={} median={}µs worst={}µs worst_iters={}",
            times.len(),
            median,
            worst_us,
            worst
        );
        assert!(median < 10_000, "median solver time {median} µs");
    }

    fn height_slope(x: i32, z: i32) -> i32 {
        72 + (x - 4) / 3 + (z - 4) / 4
    }

    fn stamp_arch(arch: WfcArchetype, seed: u64, palette: PaletteKind) -> (Lot, VolumeSink, i32) {
        let (w, d) = arch.size();
        let rect = Rect::new(4, 4, 4 + w - 1, 4 + d - 1);
        let kind = match arch {
            WfcArchetype::Cottage => BuildingKind::Cottage,
            WfcArchetype::Longhouse => BuildingKind::Longhouse,
            WfcArchetype::Townhouse => BuildingKind::Townhouse,
            WfcArchetype::Workshop => BuildingKind::Blacksmith,
            WfcArchetype::Guildhall => BuildingKind::TownHall,
            WfcArchetype::Smokehouse => BuildingKind::Smokehouse,
            WfcArchetype::Bazaar => BuildingKind::Bazaar,
            WfcArchetype::StiltHouse => BuildingKind::StiltHouse,
            WfcArchetype::FishMarket => BuildingKind::FishMarket,
        };
        let lot = with_lot_theme(palette.wfc_theme(), || {
            Lot::wfc_new(1, kind, rect, Dir::South, seed, arch)
        });
        let pal = Palette::new(palette);
        let volume = stamp_wfc_preview(&lot, &pal, height_slope);
        let floor = preview_floor(&lot, palette);
        (lot, volume, floor)
    }

    fn preview_floor(lot: &Lot, palette: PaletteKind) -> i32 {
        if palette.is_stilt() {
            return 63 + crate::stamp::STILT_FLOOR_ABOVE_SEA;
        }
        let (cx, cz) = lot.rect.center();
        let h = height_slope(cx, cz).max(64);
        h - h.rem_euclid(2)
    }

    fn is_air(volume: &VolumeSink, x: i32, y: i32, z: i32) -> bool {
        volume.get(x, y, z).is_none_or(BlockState::is_air)
    }

    fn enclosed(lot: &Lot, volume: &VolumeSink, floor: i32) -> Result<(), String> {
        let r = lot.rect;
        let mut seed = None;
        'seed: for z in r.min_z + 1..r.max_z {
            for x in r.min_x + 1..r.max_x {
                for y in floor + 1..=floor + 4 {
                    if is_air(volume, x, y, z) {
                        seed = Some((x, y, z));
                        break 'seed;
                    }
                }
            }
        }
        let seed = seed.ok_or_else(|| "no interior air".to_string())?;
        let mut seen = HashSet::new();
        let mut q = VecDeque::new();
        q.push_back(seed);
        seen.insert(seed);
        while let Some((x, y, z)) = q.pop_front() {
            if y < floor - 1 || y > floor + 32 {
                return Err(format!("vertical leak {x},{y},{z}"));
            }
            if !r.inflate(1).contains(x, z) {
                return Err(format!("escaped footprint {x},{y},{z}"));
            }
            if !r.contains(x, z) {
                continue;
            }
            for (dx, dy, dz) in [
                (1, 0, 0),
                (-1, 0, 0),
                (0, 1, 0),
                (0, -1, 0),
                (0, 0, 1),
                (0, 0, -1),
            ] {
                let n = (x + dx, y + dy, z + dz);
                if !seen.insert(n) {
                    continue;
                }
                if is_air(volume, n.0, n.1, n.2) {
                    q.push_back(n);
                }
            }
        }
        let mut sky = 0;
        for z in r.min_z + 1..r.max_z {
            for x in r.min_x + 1..r.max_x {
                let mut open = true;
                for y in floor + 2..floor + 24 {
                    if volume.get(x, y, z).is_some_and(|s| !s.is_air()) {
                        open = false;
                        break;
                    }
                }
                if open {
                    sky += 1;
                }
            }
        }
        if sky > 0 {
            return Err(format!("sky-open interior columns {sky}"));
        }
        let mut wall_gaps = 0;
        for z in r.min_z..=r.max_z {
            for x in r.min_x..=r.max_x {
                if !r.on_edge(x, z) {
                    continue;
                }
                let Some((top, _)) = volume.top(x, z) else {
                    wall_gaps += 1;
                    continue;
                };
                if is_air(volume, x, top, z) {
                    wall_gaps += 1;
                }
            }
        }
        if wall_gaps > 0 {
            return Err(format!("wall/roof gaps {wall_gaps}"));
        }
        Ok(())
    }

    fn has_door(lot: &Lot, volume: &VolumeSink, floor: i32) -> bool {
        let r = lot.rect;
        for z in r.min_z..=r.max_z {
            for x in r.min_x..=r.max_x {
                if !r.on_edge(x, z) {
                    continue;
                }
                for y in floor.saturating_sub(4)..=floor + 8 {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::OAK_DOOR.id
                        || id == Block::SPRUCE_DOOR.id
                        || id == Block::MANGROVE_DOOR.id
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    fn furniture(lot: &Lot, volume: &VolumeSink, floor: i32) -> (bool, bool, bool, bool) {
        let mut bed = false;
        let mut table = false;
        let mut light = false;
        let mut storage = false;
        let r = lot.rect;
        for z in r.min_z..=r.max_z {
            for x in r.min_x..=r.max_x {
                for y in floor..=floor + 8 {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if id == Block::WHITE_BED.id
                        || id == Block::RED_BED.id
                        || id == Block::BROWN_BED.id
                    {
                        bed = true;
                    }
                    if id == Block::CRAFTING_TABLE.id
                        || id == Block::OAK_SLAB.id
                        || id == Block::SPRUCE_SLAB.id
                        || id == Block::SANDSTONE_SLAB.id
                        || id == Block::SMOOTH_SANDSTONE_SLAB.id
                        || id == Block::MANGROVE_SLAB.id
                    {
                        table = true;
                    }
                    if id == Block::LANTERN.id || id == Block::CANDLE.id {
                        light = true;
                    }
                    if id == Block::CHEST.id || id == Block::BARREL.id {
                        storage = true;
                    }
                }
            }
        }
        (bed, table, light, storage)
    }

    fn is_roof_cap(id: pumpkin_data::BlockId) -> bool {
        id == Block::OAK_STAIRS.id
            || id == Block::SPRUCE_STAIRS.id
            || id == Block::BIRCH_STAIRS.id
            || id == Block::DARK_OAK_STAIRS.id
            || id == Block::BRICK_STAIRS.id
            || id == Block::SANDSTONE_STAIRS.id
            || id == Block::RED_SANDSTONE_STAIRS.id
            || id == Block::OAK_SLAB.id
            || id == Block::SPRUCE_SLAB.id
            || id == Block::DARK_OAK_SLAB.id
            || id == Block::BRICK_SLAB.id
            || id == Block::SANDSTONE_SLAB.id
            || id == Block::SMOOTH_SANDSTONE_SLAB.id
            || id == Block::SNOW.id
            || id == Block::OAK_PLANKS.id
            || id == Block::SPRUCE_PLANKS.id
            || id == Block::DARK_OAK_PLANKS.id
            || id == Block::BRICKS.id
            || id == Block::SANDSTONE.id
            || id == Block::CUT_SANDSTONE.id
            || id == Block::SMOOTH_SANDSTONE.id
            || id == Block::MANGROVE_STAIRS.id
            || id == Block::MANGROVE_SLAB.id
            || id == Block::MANGROVE_PLANKS.id
            || id == Block::MUD_BRICKS.id
            || id == Block::MUD_BRICK_STAIRS.id
            || id == Block::PACKED_MUD.id
    }

    fn is_roof_deco(id: pumpkin_data::BlockId) -> bool {
        id == Block::LANTERN.id
            || id == Block::CAMPFIRE.id
            || id == Block::SNOW.id
            || id == Block::IRON_CHAIN.id
    }

    fn is_parapet(id: pumpkin_data::BlockId) -> bool {
        id == Block::SANDSTONE_WALL.id
            || id == Block::STONE_BRICK_WALL.id
            || id == Block::COBBLESTONE_WALL.id
            || id == Block::BRICK_WALL.id
            || id == Block::MUD_BRICK_WALL.id
    }

    fn roof_meets_walls(lot: &Lot, volume: &VolumeSink, floor: i32) -> Result<(), String> {
        let r = lot.rect;
        let mut gaps = 0;
        for z in r.min_z..=r.max_z {
            for x in r.min_x..=r.max_x {
                if !r.on_edge(x, z) {
                    continue;
                }
                if lot
                    .wfc
                    .as_ref()
                    .and_then(|wfc| wfc.role_at(x, z, r))
                    .is_some_and(ModuleRole::is_chimney)
                {
                    continue;
                }
                let Some((mut y, _)) = volume.top(x, z) else {
                    gaps += 1;
                    continue;
                };
                while y > floor {
                    let Some(state) = volume.get(x, y, z) else {
                        break;
                    };
                    let id = Block::from_state_id(state.id).id;
                    if state.is_air() || is_roof_deco(id) || is_parapet(id) {
                        y -= 1;
                        continue;
                    }
                    break;
                }
                let Some(state) = volume.get(x, y, z) else {
                    gaps += 1;
                    continue;
                };
                let id = Block::from_state_id(state.id).id;
                if !is_roof_cap(id) {
                    gaps += 1;
                    continue;
                }
                while y > floor {
                    if is_air(volume, x, y - 1, z) {
                        gaps += 1;
                        break;
                    }
                    let Some(below) = volume.get(x, y - 1, z) else {
                        gaps += 1;
                        break;
                    };
                    let below_id = Block::from_state_id(below.id).id;
                    if is_roof_cap(below_id) || is_roof_deco(below_id) || is_parapet(below_id) {
                        y -= 1;
                        continue;
                    }
                    break;
                }
            }
        }
        if gaps > 0 {
            return Err(format!("roof not seated on walls ({gaps} columns)"));
        }
        Ok(())
    }

    fn house_stays_in_lot(lot: &Lot, volume: &VolumeSink) -> Result<(), String> {
        let r = lot.rect;
        for z in r.min_z - 2..=r.max_z + 2 {
            for x in r.min_x - 2..=r.max_x + 2 {
                if r.contains(x, z) {
                    continue;
                }
                let ground = height_slope(x, z) - 1;
                for y in ground + 1..ground + 32 {
                    if volume.get(x, y, z).is_some_and(|s| !s.is_air()) {
                        return Err(format!("WFC house wrote outside lot at {x},{y},{z}"));
                    }
                }
            }
        }
        Ok(())
    }

    fn floating(lot: &Lot, volume: &VolumeSink) -> usize {
        let r = lot.rect.inflate(1);
        let mut n = 0;
        for z in r.min_z..=r.max_z {
            for x in r.min_x..=r.max_x {
                let surface = height_slope(x, z) - 1;
                for y in surface + 1..surface + 32 {
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    if state.is_air() {
                        continue;
                    }
                    let below = volume.get(x, y - 1, z);
                    let above = volume.get(x, y + 1, z);
                    let supported = below.is_some_and(|s| !s.is_air())
                        || above.is_some_and(|s| !s.is_air())
                        || Dir::ALL.iter().any(|dir| {
                            volume
                                .get(x + dir.dx(), y, z + dir.dz())
                                .is_some_and(|s| !s.is_air())
                        });
                    if !supported {
                        n += 1;
                    }
                }
            }
        }
        n
    }

    #[test]
    fn every_archetype_is_enclosed_furnished_and_grounded() {
        let cases = [
            (WfcArchetype::Cottage, PaletteKind::Oak),
            (WfcArchetype::Longhouse, PaletteKind::Oak),
            (WfcArchetype::Townhouse, PaletteKind::Oak),
            (WfcArchetype::Workshop, PaletteKind::Oak),
            (WfcArchetype::Guildhall, PaletteKind::Oak),
            (WfcArchetype::Longhouse, PaletteKind::Spruce),
            (WfcArchetype::Smokehouse, PaletteKind::Spruce),
            (WfcArchetype::Bazaar, PaletteKind::Sandstone),
            (WfcArchetype::Townhouse, PaletteKind::Sandstone),
            (WfcArchetype::Guildhall, PaletteKind::Sandstone),
            (WfcArchetype::StiltHouse, PaletteKind::Mangrove),
            (WfcArchetype::FishMarket, PaletteKind::Mangrove),
        ];
        for (arch, palette) in cases {
            for seed in 0..8u64 {
                let (lot, volume, floor) = stamp_arch(arch, seed, palette);
                enclosed(&lot, &volume, floor)
                    .unwrap_or_else(|e| panic!("{arch:?} {palette:?} seed {seed}: {e}"));
                assert!(
                    has_door(&lot, &volume, floor),
                    "{arch:?} {palette:?} seed {seed} missing door"
                );
                let (bed, table, light, storage) = furniture(&lot, &volume, floor);
                assert!(bed, "{arch:?} {palette:?} seed {seed} missing bed");
                assert!(table, "{arch:?} {palette:?} seed {seed} missing table");
                assert!(light, "{arch:?} {palette:?} seed {seed} missing light");
                assert!(storage, "{arch:?} {palette:?} seed {seed} missing storage");
                let float = floating(&lot, &volume);
                assert_eq!(
                    float, 0,
                    "{arch:?} {palette:?} seed {seed} floating blocks {float}"
                );
                roof_meets_walls(&lot, &volume, floor)
                    .unwrap_or_else(|e| panic!("{arch:?} {palette:?} seed {seed}: {e}"));
                house_stays_in_lot(&lot, &volume)
                    .unwrap_or_else(|e| panic!("{arch:?} {palette:?} seed {seed}: {e}"));
                let collapse = lot.wfc.as_ref().expect("wfc");
                assert_eq!(
                    collapse.cells.len(),
                    collapse.width as usize * collapse.depth as usize
                );
            }
        }
    }

    #[test]
    fn follows_sloped_terrain_with_foundations() {
        let (lot, volume, floor) = stamp_arch(WfcArchetype::Cottage, 77, PaletteKind::Oak);
        let mut stilts = 0;
        for z in lot.rect.min_z..=lot.rect.max_z {
            for x in lot.rect.min_x..=lot.rect.max_x {
                let ground = height_slope(x, z) - 1;
                if ground < floor {
                    let mut filled = 0;
                    for y in ground..floor {
                        if volume.get(x, y, z).is_some_and(|s| !s.is_air()) {
                            filled += 1;
                        }
                    }
                    if filled == floor - ground {
                        stilts += 1;
                    }
                }
                assert_eq!(
                    height_slope(x, z),
                    72 + (x - 4) / 3 + (z - 4) / 4,
                    "terrain flattened at {x},{z}"
                );
            }
        }
        assert!(stilts >= 4, "expected foundations/stilts, got {stilts}");
    }

    #[test]
    fn wfc_lots_in_a_settlement_have_a_road_door() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            6,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let wfc_lots: Vec<_> = plan.lots.iter().filter(|lot| lot.wfc.is_some()).collect();
        assert!(
            wfc_lots.len() >= 4,
            "expected mixed WFC houses, got {}",
            wfc_lots.len()
        );
        let palettes_ok = plan.lots.iter().all(|_| plan.palette == PaletteKind::Oak);
        assert!(palettes_ok);
        let mut connected = 0;
        for lot in &wfc_lots {
            let Some(wfc) = lot.wfc.as_ref() else {
                continue;
            };
            let Some((lx, lz)) = wfc.door_local() else {
                continue;
            };
            let x = lot.rect.min_x + lx as i32;
            let z = lot.rect.min_z + lz as i32;
            let mut reached = false;
            let mut seen = HashSet::new();
            let mut q = VecDeque::new();
            q.push_back((x + lot.facing.dx(), z + lot.facing.dz()));
            while let Some((cx, cz)) = q.pop_front() {
                if !seen.insert((cx, cz)) {
                    continue;
                }
                if seen.len() > 400 {
                    break;
                }
                let kind = plan.occ.kind(cx, cz);
                if kind.is_road_surface() {
                    reached = true;
                    break;
                }
                if matches!(
                    kind,
                    crate::cells::CellKind::Eave
                        | crate::cells::CellKind::Plaza
                        | crate::cells::CellKind::Green
                        | crate::cells::CellKind::Empty
                ) {
                    for dir in Dir::ALL {
                        q.push_back((cx + dir.dx(), cz + dir.dz()));
                    }
                }
            }
            if reached {
                connected += 1;
            }
        }
        assert!(
            connected >= 1,
            "no WFC door reached the road network ({connected}/{})",
            wfc_lots.len()
        );
    }

    #[test]
    fn wfc_settlement_buildings_do_not_overlap() {
        let cases = [
            (20_261_025u64, 0, 0, PaletteKind::Oak),
            (7, 0, 0, PaletteKind::Spruce),
            (42, 0, 0, PaletteKind::Sandstone),
            (11, 1, 0, PaletteKind::Oak),
            (19, 0, 1, PaletteKind::Spruce),
            (314_159, 1, 1, PaletteKind::Sandstone),
            (23, 0, 0, PaletteKind::Mangrove),
            (29, 1, 0, PaletteKind::Mangrove),
        ];
        for (seed, cell_x, cell_z, palette) in cases {
            let origin = town_in_cell(seed, cell_x, cell_z);
            let grid = HeightGrid::synthetic_slope(
                origin.x - 360,
                origin.z - 360,
                origin.x + 360,
                origin.z + 360,
                8,
                80,
                18,
                6,
            );
            let plan = build_plan(seed, origin, grid, palette);
            for (i, a) in plan.lots.iter().enumerate() {
                for b in plan.lots.iter().skip(i + 1) {
                    assert!(
                        !a.rect.intersects(b.rect),
                        "{palette:?} seed {seed} cell {cell_x},{cell_z} lots {} and {} share a column",
                        a.id,
                        b.id
                    );
                }
            }
            let wfc_n = plan.lots.iter().filter(|lot| lot.wfc.is_some()).count();
            assert!(
                wfc_n > 0,
                "{palette:?} seed {seed} cell {cell_x},{cell_z} expected WFC houses"
            );
            if seed != 20_261_025 {
                continue;
            }
            let volume = fill_volume(&plan);
            for lot in plan.lots.iter().filter(|lot| lot.wfc.is_some()) {
                for z in lot.rect.min_z - 1..=lot.rect.max_z + 1 {
                    for x in lot.rect.min_x - 1..=lot.rect.max_x + 1 {
                        if lot.rect.contains(x, z) {
                            continue;
                        }
                        let kind = plan.occ.kind(x, z);
                        if kind == CellKind::Building {
                            continue;
                        }
                        if kind == CellKind::Eave
                            && crate::stamp::nearest_eave_lot(&plan, x, z)
                                .is_some_and(|owner| owner.id != lot.id)
                        {
                            continue;
                        }
                        if !matches!(
                            kind,
                            CellKind::Eave | CellKind::Empty | CellKind::Green | CellKind::Plaza
                        ) {
                            continue;
                        }
                        let ground = plan.heights.height(x, z) - 1;
                        for y in ground + 1..ground + 28 {
                            if let Some(state) = volume.get(x, y, z).filter(|s| !s.is_air()) {
                                panic!(
                                    "WFC lot {} wrote outside its lot at {x},{y},{z} kind={:?} block={}",
                                    lot.id,
                                    plan.occ.kind(x, z),
                                    Block::from_state_id(state.id).name
                                );
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn biome_palettes_stay_on_wfc_houses() {
        for palette in [
            PaletteKind::Oak,
            PaletteKind::Spruce,
            PaletteKind::Sandstone,
            PaletteKind::Mangrove,
        ] {
            let arch = match palette {
                PaletteKind::Oak => WfcArchetype::Townhouse,
                PaletteKind::Spruce => WfcArchetype::Longhouse,
                PaletteKind::Sandstone => WfcArchetype::Bazaar,
                PaletteKind::Mangrove => WfcArchetype::StiltHouse,
            };
            let (lot, volume, floor) = stamp_arch(arch, 101, palette);
            enclosed(&lot, &volume, floor).unwrap_or_else(|e| panic!("{palette:?}: {e}"));
            roof_meets_walls(&lot, &volume, floor).unwrap_or_else(|e| panic!("{palette:?}: {e}"));
            house_stays_in_lot(&lot, &volume).unwrap_or_else(|e| panic!("{palette:?}: {e}"));
            assert!(has_door(&lot, &volume, floor), "{palette:?} door");
        }
    }

    #[test]
    fn swamp_boardwalks_connect_to_roads() {
        let origin = town_in_cell(23, 1, 0);
        let grid = HeightGrid::synthetic_marsh(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            66,
            58,
        );
        let plan = build_plan(23, origin, grid, PaletteKind::Mangrove);
        let mut boardwalks = 0usize;
        let mut dangling = 0usize;
        for z in plan.town.min_z - 16..=plan.town.max_z + 16 {
            for x in plan.town.min_x - 16..=plan.town.max_x + 16 {
                if plan.occ.kind(x, z) != CellKind::Boardwalk {
                    continue;
                }
                boardwalks += 1;
                let n = Dir::ALL
                    .iter()
                    .filter(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()).is_road_surface())
                    .count();
                let at_door = Dir::ALL
                    .iter()
                    .any(|dir| plan.occ.kind(x + dir.dx(), z + dir.dz()) == CellKind::Building);
                if n <= 1 && !at_door {
                    dangling += 1;
                }
            }
        }
        assert!(
            boardwalks >= 8,
            "expected swamp boardwalks, got {boardwalks}"
        );
        assert_eq!(dangling, 0, "dangling boardwalk stubs: {dangling}");
        let report = crate::roads::check_plan_roads(&plan);
        assert!(
            report.ok(),
            "swamp boardwalk walk-test: {}",
            report.render()
        );
        let in_town: Vec<_> = plan
            .lots
            .iter()
            .filter(|lot| plan.town.inflate(12).intersects(lot.rect))
            .collect();
        let mut doors_linked = 0;
        for lot in &in_town {
            let (dx, dz) = (lot.facing.dx(), lot.facing.dz());
            let (sx, sz) = match lot.facing {
                Dir::North => (lot.rect.center().0, lot.rect.min_z),
                Dir::South => (lot.rect.center().0, lot.rect.max_z),
                Dir::West => (lot.rect.min_x, lot.rect.center().1),
                Dir::East => (lot.rect.max_x, lot.rect.center().1),
            };
            let start = (sx + dx, sz + dz);
            let mut seen = HashSet::new();
            let mut q = VecDeque::from([start]);
            let mut reached = plan.occ.kind(start.0, start.1).is_road_surface();
            while let Some((x, z)) = q.pop_front() {
                if !seen.insert((x, z)) || seen.len() > 2400 {
                    continue;
                }
                let kind = plan.occ.kind(x, z);
                if kind.is_road_surface() {
                    reached = true;
                    break;
                }
                if matches!(
                    kind,
                    CellKind::Empty
                        | CellKind::Green
                        | CellKind::Plaza
                        | CellKind::Eave
                        | CellKind::Hedge
                        | CellKind::HerbGarden
                ) {
                    for dir in Dir::ALL {
                        q.push_back((x + dir.dx(), z + dir.dz()));
                    }
                }
            }
            if reached {
                doors_linked += 1;
            }
        }
        assert!(
            doors_linked >= in_town.len().saturating_sub(2).max(1),
            "doors linked to roads {doors_linked}/{}",
            in_town.len()
        );
        let stilt_lots = plan
            .lots
            .iter()
            .filter(|lot| {
                matches!(
                    lot.kind,
                    BuildingKind::StiltHouse | BuildingKind::FishMarket | BuildingKind::Cottage
                )
            })
            .count();
        let civic = plan.lots.iter().any(|lot| {
            matches!(
                lot.kind,
                BuildingKind::Chapel | BuildingKind::TownHall | BuildingKind::FishMarket
            )
        });
        let mut palisade = 0usize;
        for z in plan.town.min_z - 4..=plan.town.max_z + 4 {
            for x in plan.town.min_x - 4..=plan.town.max_x + 4 {
                if plan.occ.kind(x, z) == CellKind::Palisade {
                    palisade += 1;
                }
            }
        }
        assert!(
            in_town.len() >= 16,
            "stilt town too sparse: {} lots",
            in_town.len()
        );
        assert!(
            stilt_lots >= 3,
            "mangrove town should place stilt houses, got {stilt_lots}"
        );
        assert!(civic, "mangrove town needs a hall, chapel, or fish market");
        assert!(palisade >= 20, "mangrove palisade too short: {palisade}");
        let (lot, volume, floor) = stamp_arch(WfcArchetype::StiltHouse, 3, PaletteKind::Mangrove);
        let mut posts = 0usize;
        let mut water_under = 0usize;
        for z in lot.rect.min_z..=lot.rect.max_z {
            for x in lot.rect.min_x..=lot.rect.max_x {
                for y in floor - 8..floor - 1 {
                    if let Some(state) = volume.get(x, y, z) {
                        let id = Block::from_state_id(state.id).id;
                        if id == Block::MANGROVE_LOG.id {
                            posts += 1;
                        }
                        if id == Block::WATER.id {
                            water_under += 1;
                        }
                    }
                }
            }
        }
        assert!(posts >= 16, "expected visible mangrove posts, got {posts}");
        assert!(
            water_under >= 8,
            "stilt undercroft should keep water, got {water_under}"
        );
        enclosed(&lot, &volume, floor).unwrap_or_else(|e| panic!("stilt living deck: {e}"));
        roof_meets_walls(&lot, &volume, floor).unwrap_or_else(|e| panic!("stilt roof: {e}"));
        let bailey = plan.castle.bounds.deflate(8);
        let bailey_lots = plan
            .lots
            .iter()
            .filter(|lot| bailey.intersects(lot.rect))
            .count();
        let mut bailey_yards = 0usize;
        for z in bailey.min_z..=bailey.max_z {
            for x in bailey.min_x..=bailey.max_x {
                if matches!(
                    plan.occ.kind(x, z),
                    CellKind::Green | CellKind::Hedge | CellKind::HerbGarden | CellKind::Plaza
                ) {
                    bailey_yards += 1;
                }
            }
        }
        assert!(
            bailey_lots >= 2 || bailey_yards >= 40,
            "swamp bailey empty: lots {bailey_lots} yards {bailey_yards}"
        );
    }

    #[test]
    fn swamp_stilt_posts_visible_on_town_stamp() {
        let origin = town_in_cell(23, 1, 0);
        let grid = HeightGrid::synthetic_marsh(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            66,
            58,
        );
        let plan = build_plan(23, origin, grid, PaletteKind::Mangrove);
        let volume = fill_volume(&plan);
        let sea = plan.heights.sea_level;
        let deck = sea + crate::stamp::STILT_FLOOR_ABOVE_SEA - 1;
        let mut checked = 0usize;
        for lot in &plan.lots {
            if !matches!(
                lot.kind,
                BuildingKind::StiltHouse | BuildingKind::FishMarket | BuildingKind::Cottage
            ) {
                continue;
            }
            if !plan.town.inflate(8).intersects(lot.rect) {
                continue;
            }
            let mut gap_cols = 0usize;
            let mut post_cols = 0usize;
            let mut wall_cols = 0usize;
            for z in lot.rect.min_z..=lot.rect.max_z {
                for x in lot.rect.min_x..=lot.rect.max_x {
                    if !lot.rect.on_edge(x, z) {
                        continue;
                    }
                    let mut open = 0i32;
                    let mut logs = 0i32;
                    let mut other = 0i32;
                    for y in sea + 1..deck {
                        match volume.get(x, y, z) {
                            None => open += 1,
                            Some(state) if state.is_air() => open += 1,
                            Some(state) => {
                                let id = Block::from_state_id(state.id).id;
                                if id == Block::WATER.id || id == Block::MUD.id {
                                    open += 1;
                                } else if id == Block::MANGROVE_LOG.id
                                    || id == Block::MANGROVE_FENCE.id
                                {
                                    logs += 1;
                                } else {
                                    other += 1;
                                }
                            }
                        }
                    }
                    if logs >= 2 && other == 0 {
                        post_cols += 1;
                    } else if open >= 2 && other == 0 && logs == 0 {
                        gap_cols += 1;
                    } else if other >= 2 {
                        wall_cols += 1;
                    }
                }
            }
            assert!(
                post_cols >= 4,
                "lot {} perimeter posts {post_cols} (need visible mangrove posts)",
                lot.id
            );
            assert!(
                gap_cols >= 4,
                "lot {} air/water undercroft columns {gap_cols} (walls still fill the waterline)",
                lot.id
            );
            assert!(
                wall_cols == 0,
                "lot {} solid wall columns {wall_cols} between deck and water",
                lot.id
            );
            checked += 1;
        }
        assert!(checked >= 4, "no stilt lots on the town stamp ({checked})");
    }

    #[test]
    fn round41_writes_wfc_artifacts() {
        let origin = town_in_cell(20_261_025, 0, 0);
        let grid = HeightGrid::synthetic_slope(
            origin.x - 360,
            origin.z - 360,
            origin.x + 360,
            origin.z + 360,
            8,
            80,
            18,
            6,
        );
        let plan = build_plan(20_261_025, origin, grid, PaletteKind::Oak);
        let volume = crate::stamp::fill_volume(&plan);
        for dir in crate::render::round41_artifact_dirs() {
            crate::render::write_round41_renders(&plan, &volume, &dir, "round41")
                .expect("round41 renders");
        }
    }

    #[test]
    fn round42_writes_biome_theme_artifacts() {
        let cases = [
            (20_261_025u64, PaletteKind::Oak),
            (7, PaletteKind::Spruce),
            (314_159, PaletteKind::Sandstone),
            (23, PaletteKind::Mangrove),
        ];
        for (seed, palette) in cases {
            let origin = town_in_cell(seed, 0, 0);
            let grid = if palette == PaletteKind::Mangrove {
                HeightGrid::synthetic_marsh(
                    origin.x - 360,
                    origin.z - 360,
                    origin.x + 360,
                    origin.z + 360,
                    8,
                    66,
                    58,
                )
            } else {
                HeightGrid::synthetic_slope(
                    origin.x - 360,
                    origin.z - 360,
                    origin.x + 360,
                    origin.z + 360,
                    8,
                    80,
                    18,
                    6,
                )
            };
            let plan = build_plan(seed, origin, grid, palette);
            let volume = crate::stamp::fill_volume(&plan);
            for dir in crate::render::round41_artifact_dirs() {
                crate::render::write_round42_renders(&plan, &volume, &dir, "round42")
                    .expect("round42 theme renders");
                crate::render::write_round42_spacing_renders(&plan, &volume, &dir, "round42")
                    .expect("round42 spacing renders");
            }
        }
        for dir in crate::render::round41_artifact_dirs() {
            crate::render::write_round42_theme_extras(&dir, "round42").expect("round42 extras");
        }
    }

    #[test]
    #[ignore = "real-chunk stamps take ~2.3h; cargo test -- --ignored"]
    #[expect(
        clippy::print_stderr,
        reason = "per-seed progress so a 5-seed real-chunk render hang is visible"
    )]
    fn round45_writes_hilly_terrain_artifacts() {
        use pumpkin_data::dimension::Dimension;
        use pumpkin_util::world_seed::Seed;
        use pumpkin_world::generation::get_world_gen;
        use std::path::PathBuf;
        use std::sync::Arc;

        let primary = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts");
        std::fs::create_dir_all(&primary).expect("artifact dir");
        for (seed, cell_x, cell_z) in crate::render::hilly_theme_cases() {
            eprintln!("round45 seed {seed} cell {cell_x},{cell_z}: planning");
            let boxed = get_world_gen(
                Seed(seed),
                Dimension::OVERWORLD,
                false,
                Vec::new(),
                String::new(),
            );
            let world_gen = Arc::from(boxed);
            crate::height::register_world_gen(Arc::clone(&world_gen));
            crate::marker::register_hooks(world_gen.extensions());
            let plan = crate::plan::plan_for(seed, cell_x, cell_z, &world_gen);
            eprintln!(
                "round45 seed {seed}: stamp {}x{} palette={:?}",
                plan.bounds.width(),
                plan.bounds.depth(),
                plan.palette
            );
            let (cx, cz) = plan.town.center();
            let wide = crate::geom::Rect::new(cx - 256, cz - 256, cx + 255, cz + 255);
            let volume = crate::chunk_fill::fill_volume_from_chunks_in(&plan, &world_gen, wide);
            let grade = crate::stamp::grade_report(&plan, &volume);
            eprintln!(
                "round45 seed {seed}: open {}% cut/fill {}/{} slope_rej {} worst {}",
                grade.open_ground_changed_pct(),
                grade.max_lot_cut,
                grade.max_lot_fill,
                plan.slope_rejects,
                grade.worst_lot
            );
            assert!(
                grade.open_ground_changed_pct() <= 10,
                "seed {seed} cell {cell_x},{cell_z} open-ground 2+ {}%",
                grade.open_ground_changed_pct()
            );
            assert!(
                grade.max_lot_cut <= 3 && grade.max_lot_fill <= 3,
                "seed {seed} cell {cell_x},{cell_z} lot cut/fill {}/{} {}",
                grade.max_lot_cut,
                grade.max_lot_fill,
                grade.worst_lot
            );
            assert_eq!(
                grade.lots_over_cut_fill, 0,
                "seed {seed} lots over cut/fill {}",
                grade.lots_over_cut_fill
            );
            crate::render::write_round45_renders(&plan, &volume, &primary, "round45")
                .expect("round45 grade renders");
            crate::render::write_round45_spacing_renders(&plan, &volume, &primary, "round45")
                .expect("round45 spacing renders");
            let theme = plan.palette.label();
            let names = [
                format!("round45-{theme}-grade-panel.png"),
                format!("round45-{theme}-iso.png"),
                format!("round45-{theme}-grade.txt"),
                format!("round45-{theme}-wide-topdown.png"),
                format!("round45-{theme}-spacing.txt"),
                format!("round45-{theme}-street.png"),
                format!("round45-{theme}-street-sw.png"),
            ];
            for dir in crate::render::round41_artifact_dirs() {
                if dir == primary {
                    continue;
                }
                let _ = std::fs::create_dir_all(&dir);
                for name in &names {
                    let _ = std::fs::copy(primary.join(name), dir.join(name));
                }
            }
        }
        crate::render::write_round42_theme_extras(&primary, "round45").expect("round45 extras");
    }
}
