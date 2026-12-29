//! In-memory arena snapshot, player-placed tracking, and instant reset.

use rustc_hash::{FxHashMap, FxHashSet};

use crate::catalog::BwBlock;
use crate::team::TeamColor;

pub type BlockPos3 = (i32, i32, i32);

/// Packed arena: original map blocks plus live overlay.
#[derive(Debug, Clone)]
pub struct Arena {
    pub original: FxHashMap<BlockPos3, BwBlock>,
    pub live: FxHashMap<BlockPos3, BwBlock>,
    pub player_placed: FxHashSet<BlockPos3>,
    pub min: BlockPos3,
    pub max: BlockPos3,
    pub void_y: i32,
}

impl Arena {
    #[must_use]
    pub fn new(original: FxHashMap<BlockPos3, BwBlock>, void_y: i32) -> Self {
        let (min, max) = bounds(&original);
        let live = original.clone();
        Self {
            original,
            live,
            player_placed: FxHashSet::default(),
            min,
            max,
            void_y,
        }
    }

    #[must_use]
    pub fn get(&self, pos: BlockPos3) -> BwBlock {
        self.live.get(&pos).copied().unwrap_or(BwBlock::Air)
    }

    #[must_use]
    pub fn solid(&self, pos: BlockPos3) -> bool {
        !self.get(pos).is_air()
    }

    /// Highest solid block at `(x, z)` in `[from_y - down, from_y + up]`.
    #[must_use]
    pub fn floor_y(&self, x: i32, z: i32, from_y: i32, down: i32, up: i32) -> Option<i32> {
        let lo = from_y.saturating_sub(down);
        let hi = from_y.saturating_add(up);
        (lo..=hi).rev().find(|&y| self.solid((x, y, z)))
    }

    pub fn set_player_block(&mut self, pos: BlockPos3, block: BwBlock) -> bool {
        if !self.in_build_bounds(pos) {
            return false;
        }
        if !self.get(pos).is_air() {
            return false;
        }
        self.live.insert(pos, block);
        self.player_placed.insert(pos);
        true
    }

    /// Players and explosions may only break player-placed blocks or enemy beds.
    pub fn try_break(
        &mut self,
        pos: BlockPos3,
        breaker_team: Option<TeamColor>,
        explosion: bool,
    ) -> BreakResult {
        let block = self.get(pos);
        if block.is_air() {
            return BreakResult::Nothing;
        }
        if let Some(bed_team) = block.bed_team() {
            if breaker_team == Some(bed_team) {
                return BreakResult::OwnBed;
            }
            self.live.insert(pos, BwBlock::Air);
            let other = match block {
                BwBlock::Bed(_) => (pos.0, pos.1, pos.2 + 1),
                BwBlock::BedHead(_) => (pos.0, pos.1, pos.2 - 1),
                _ => pos,
            };
            if self.get(other).bed_team() == Some(bed_team) {
                self.live.insert(other, BwBlock::Air);
            }
            return BreakResult::Bed(bed_team);
        }
        if !self.player_placed.contains(&pos) {
            return BreakResult::MapProtected;
        }
        if explosion && block.blast_proof() {
            return BreakResult::BlastProof;
        }
        self.live.insert(pos, BwBlock::Air);
        self.player_placed.remove(&pos);
        BreakResult::Broken(block)
    }

    pub fn explode(&mut self, center: BlockPos3, radius: i32) -> Vec<(BlockPos3, BwBlock)> {
        let mut broken = Vec::new();
        for x in center.0 - radius..=center.0 + radius {
            for y in center.1 - radius..=center.1 + radius {
                for z in center.2 - radius..=center.2 + radius {
                    let pos = (x, y, z);
                    let dx = f64::from(x - center.0);
                    let dy = f64::from(y - center.1);
                    let dz = f64::from(z - center.2);
                    if dx * dx + dy * dy + dz * dz > f64::from(radius * radius) {
                        continue;
                    }
                    if let BreakResult::Broken(block) = self.try_break(pos, None, true) {
                        broken.push((pos, block));
                    }
                }
            }
        }
        broken
    }

    /// Instant reset: restore original blocks, drop player-placed overlay.
    pub fn reset(&mut self) {
        self.live.clone_from(&self.original);
        self.player_placed.clear();
    }

    #[must_use]
    pub fn in_build_bounds(&self, pos: BlockPos3) -> bool {
        pos.0 >= self.min.0
            && pos.0 <= self.max.0
            && pos.1 >= self.min.1
            && pos.1 <= self.max.1
            && pos.2 >= self.min.2
            && pos.2 <= self.max.2
            && pos.1 > self.void_y
    }

    #[must_use]
    pub fn is_void(&self, y: f64) -> bool {
        y < f64::from(self.void_y)
    }

    pub fn insert_original(&mut self, pos: BlockPos3, block: BwBlock) {
        self.original.insert(pos, block);
        self.live.insert(pos, block);
        expand(&mut self.min, &mut self.max, pos);
    }

    /// Positions whose live state differs from the snapshot (for world apply).
    #[must_use]
    pub fn dirty_since_original(&self) -> Vec<(BlockPos3, BwBlock)> {
        let mut out = Vec::new();
        for (pos, live) in &self.live {
            if self.original.get(pos) != Some(live) {
                out.push((*pos, *live));
            }
        }
        for pos in &self.original {
            if !self.live.contains_key(pos.0) {
                out.push((*pos.0, BwBlock::Air));
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakResult {
    Nothing,
    MapProtected,
    OwnBed,
    BlastProof,
    Broken(BwBlock),
    Bed(TeamColor),
}

fn bounds(map: &FxHashMap<BlockPos3, BwBlock>) -> (BlockPos3, BlockPos3) {
    let mut min = (0, 0, 0);
    let mut max = (0, 64, 0);
    let mut first = true;
    for pos in map.keys() {
        if first {
            min = *pos;
            max = *pos;
            first = false;
        } else {
            expand(&mut min, &mut max, *pos);
        }
    }
    (min, max)
}

fn expand(min: &mut BlockPos3, max: &mut BlockPos3, pos: BlockPos3) {
    min.0 = min.0.min(pos.0);
    min.1 = min.1.min(pos.1);
    min.2 = min.2.min(pos.2);
    max.0 = max.0.max(pos.0);
    max.1 = max.1.max(pos.1);
    max.2 = max.2.max(pos.2);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn island() -> Arena {
        let mut blocks = FxHashMap::default();
        for x in 0..8 {
            for z in 0..8 {
                blocks.insert((x, 64, z), BwBlock::Sandstone);
            }
        }
        blocks.insert((3, 65, 3), BwBlock::Bed(TeamColor::Red));
        blocks.insert((3, 65, 4), BwBlock::BedHead(TeamColor::Red));
        Arena::new(blocks, 0)
    }

    #[test]
    fn floor_y_finds_highest_solid() {
        let a = island();
        assert_eq!(a.floor_y(2, 2, 70, 10, 2), Some(64));
        assert!(a.floor_y(20, 20, 70, 4, 2).is_none());
        assert!(a.solid((2, 64, 2)));
        assert!(!a.solid((2, 66, 2)));
    }

    #[test]
    fn map_blocks_are_protected() {
        let mut a = island();
        assert_eq!(
            a.try_break((2, 64, 2), Some(TeamColor::Blue), false),
            BreakResult::MapProtected
        );
        assert_eq!(a.get((2, 64, 2)), BwBlock::Sandstone);
    }

    #[test]
    fn player_blocks_break_and_reset() {
        let mut a = island();
        assert!(a.set_player_block((2, 65, 2), BwBlock::Wool(TeamColor::Blue)));
        assert_eq!(
            a.try_break((2, 65, 2), Some(TeamColor::Red), false),
            BreakResult::Broken(BwBlock::Wool(TeamColor::Blue))
        );
        assert!(a.set_player_block((2, 65, 2), BwBlock::Wool(TeamColor::Blue)));
        a.reset();
        assert_eq!(a.get((2, 65, 2)), BwBlock::Air);
        assert!(a.player_placed.is_empty());
        assert_eq!(a.get((2, 64, 2)), BwBlock::Sandstone);
    }

    #[test]
    fn cannot_break_own_bed_enemy_can() {
        let mut a = island();
        assert_eq!(
            a.try_break((3, 65, 3), Some(TeamColor::Red), false),
            BreakResult::OwnBed
        );
        assert_eq!(
            a.try_break((3, 65, 3), Some(TeamColor::Blue), false),
            BreakResult::Bed(TeamColor::Red)
        );
        assert!(a.get((3, 65, 3)).is_air());
        assert!(a.get((3, 65, 4)).is_air());
    }

    #[test]
    fn explosion_skips_glass_and_map() {
        let mut a = island();
        a.set_player_block((4, 65, 4), BwBlock::Wool(TeamColor::Blue));
        a.set_player_block((5, 65, 4), BwBlock::Glass(TeamColor::Blue));
        a.explode((4, 65, 4), 2);
        assert_eq!(a.get((4, 65, 4)), BwBlock::Air);
        assert_eq!(a.get((5, 65, 4)), BwBlock::Glass(TeamColor::Blue));
        assert_eq!(a.get((4, 64, 4)), BwBlock::Sandstone);
    }
}
