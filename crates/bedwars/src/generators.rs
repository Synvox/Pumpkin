//! Team forges plus diamond/emerald generators with Hypixel 4v4v4v4 rates.

use crate::catalog::Currency;
use crate::team::TeamColor;
use crate::timeline::GameEvent;
use crate::upgrades::ForgeTier;

/// Ticks per second used by generator math.
pub const TPS: u32 = 20;

/// Fast iron: 2 iron / sec = 1 iron every 10 ticks.
pub const FAST_IRON_INTERVAL: u32 = 10;
/// 1 gold / 5s.
pub const GOLD_INTERVAL: u32 = 100;
pub const IRON_CAP: u16 = 64;
pub const GOLD_CAP: u16 = 16;
pub const FORGE_EMERALD_CAP: u16 = 4;

/// Diamond generator intervals by tier.
pub const DIAMOND_T1: u32 = 30 * TPS;
pub const DIAMOND_T2: u32 = 23 * TPS;
pub const DIAMOND_T3: u32 = 12 * TPS;
pub const DIAMOND_CAP_T1: u16 = 4;
pub const DIAMOND_CAP_T3: u16 = 8;

/// Emerald generator intervals.
pub const EMERALD_T1: u32 = 65 * TPS;
pub const EMERALD_T2: u32 = 45 * TPS;
pub const EMERALD_T3: u32 = 30 * TPS;
pub const EMERALD_CAP: u16 = 4;

/// Pickup radius for forge splitting (blocks).
pub const FORGE_SPLIT_RADIUS: f64 = 2.5;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GenKind {
    Forge(TeamColor),
    Diamond,
    Emerald,
}

#[derive(Debug, Clone)]
pub struct Generator {
    pub kind: GenKind,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub progress: f32,
    pub ground_iron: u16,
    pub ground_gold: u16,
    pub ground_diamond: u16,
    pub ground_emerald: u16,
}

impl Generator {
    #[must_use]
    pub fn forge(team: TeamColor, x: f64, y: f64, z: f64) -> Self {
        Self {
            kind: GenKind::Forge(team),
            x,
            y,
            z,
            progress: 0.0,
            ground_iron: 0,
            ground_gold: 0,
            ground_diamond: 0,
            ground_emerald: 0,
        }
    }

    #[must_use]
    pub fn diamond(x: f64, y: f64, z: f64) -> Self {
        Self {
            kind: GenKind::Diamond,
            x,
            y,
            z,
            progress: 0.0,
            ground_iron: 0,
            ground_gold: 0,
            ground_diamond: 0,
            ground_emerald: 0,
        }
    }

    #[must_use]
    pub fn emerald(x: f64, y: f64, z: f64) -> Self {
        Self {
            kind: GenKind::Emerald,
            x,
            y,
            z,
            progress: 0.0,
            ground_iron: 0,
            ground_gold: 0,
            ground_diamond: 0,
            ground_emerald: 0,
        }
    }

    #[must_use]
    pub fn distance_sq(&self, x: f64, y: f64, z: f64) -> f64 {
        let dx = self.x - x;
        let dy = self.y - y;
        let dz = self.z - z;
        dx * dx + dy * dy + dz * dz
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiamondTier {
    I,
    Ii,
    Iii,
}

impl DiamondTier {
    #[must_use]
    pub const fn interval(self) -> u32 {
        match self {
            Self::I => DIAMOND_T1,
            Self::Ii => DIAMOND_T2,
            Self::Iii => DIAMOND_T3,
        }
    }

    #[must_use]
    pub const fn cap(self) -> u16 {
        match self {
            Self::I | Self::Ii => DIAMOND_CAP_T1,
            Self::Iii => DIAMOND_CAP_T3,
        }
    }

    #[must_use]
    pub const fn from_tick(tick: u64) -> Self {
        if tick >= GameEvent::DiamondIii.tick() {
            Self::Iii
        } else if tick >= GameEvent::DiamondIi.tick() {
            Self::Ii
        } else {
            Self::I
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::I => "I",
            Self::Ii => "II",
            Self::Iii => "III",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmeraldTier {
    I,
    Ii,
    Iii,
}

impl EmeraldTier {
    #[must_use]
    pub const fn interval(self) -> u32 {
        match self {
            Self::I => EMERALD_T1,
            Self::Ii => EMERALD_T2,
            Self::Iii => EMERALD_T3,
        }
    }

    #[must_use]
    pub const fn cap(self) -> u16 {
        EMERALD_CAP
    }

    #[must_use]
    pub const fn from_tick(tick: u64) -> Self {
        if tick >= GameEvent::EmeraldIii.tick() {
            Self::Iii
        } else if tick >= GameEvent::EmeraldIi.tick() {
            Self::Ii
        } else {
            Self::I
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::I => "I",
            Self::Ii => "II",
            Self::Iii => "III",
        }
    }
}

/// A resource grant produced this tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpawnDrop {
    pub currency: Currency,
    pub amount: u16,
}

/// Per-forge tick counters so rates stay exact.
#[derive(Debug, Clone, Default)]
pub struct ForgeClock {
    pub iron_acc: f32,
    pub gold_acc: f32,
    pub emerald_acc: f32,
}

impl ForgeClock {
    pub fn tick(&mut self, forge: ForgeTier) -> Vec<SpawnDrop> {
        let mult = forge.resource_multiplier();
        self.iron_acc += mult;
        self.gold_acc += mult;
        let mut out = Vec::new();
        let iron_every = FAST_IRON_INTERVAL as f32;
        while self.iron_acc >= iron_every {
            self.iron_acc -= iron_every;
            out.push(SpawnDrop {
                currency: Currency::Iron,
                amount: 1,
            });
        }
        let gold_every = GOLD_INTERVAL as f32;
        while self.gold_acc >= gold_every {
            self.gold_acc -= gold_every;
            out.push(SpawnDrop {
                currency: Currency::Gold,
                amount: 1,
            });
        }
        if forge.drops_emerald() {
            self.emerald_acc += 1.0;
            let every = forge.emerald_interval_ticks() as f32;
            while self.emerald_acc >= every {
                self.emerald_acc -= every;
                out.push(SpawnDrop {
                    currency: Currency::Emerald,
                    amount: 1,
                });
            }
        }
        out
    }
}

#[derive(Debug, Clone, Default)]
pub struct SharedGenClock {
    pub acc: f32,
}

impl SharedGenClock {
    pub fn tick_diamond(&mut self, tier: DiamondTier, ground: &mut u16) -> u16 {
        self.acc += 1.0;
        let mut spawned = 0u16;
        let every = tier.interval() as f32;
        while self.acc >= every {
            self.acc -= every;
            if *ground < tier.cap() {
                *ground += 1;
                spawned += 1;
            }
        }
        spawned
    }

    pub fn tick_emerald(&mut self, tier: EmeraldTier, ground: &mut u16) -> u16 {
        self.acc += 1.0;
        let mut spawned = 0u16;
        let every = tier.interval() as f32;
        while self.acc >= every {
            self.acc -= every;
            if *ground < tier.cap() {
                *ground += 1;
                spawned += 1;
            }
        }
        spawned
    }
}

/// Split a forge drop: each teammate in range gets a copy, else it sits on the ground.
pub fn split_or_ground(
    drops: &[SpawnDrop],
    n_teammates: usize,
    ground_iron: &mut u16,
    ground_gold: &mut u16,
    ground_emerald: &mut u16,
) -> Vec<Vec<SpawnDrop>> {
    if n_teammates == 0 {
        for drop in drops {
            match drop.currency {
                Currency::Iron if *ground_iron < IRON_CAP => *ground_iron += drop.amount,
                Currency::Gold if *ground_gold < GOLD_CAP => *ground_gold += drop.amount,
                Currency::Emerald if *ground_emerald < FORGE_EMERALD_CAP => {
                    *ground_emerald += drop.amount;
                }
                _ => {}
            }
        }
        return Vec::new();
    }
    (0..n_teammates).map(|_| drops.to_vec()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_iron_two_per_second() {
        let mut clock = ForgeClock::default();
        let mut iron = 0u16;
        for _ in 0..TPS {
            for drop in clock.tick(ForgeTier::None) {
                if drop.currency == Currency::Iron {
                    iron += drop.amount;
                }
            }
        }
        assert_eq!(iron, 2);
    }

    #[test]
    fn gold_twelve_per_minute() {
        let mut clock = ForgeClock::default();
        let mut gold = 0u16;
        for _ in 0..60 * TPS {
            for drop in clock.tick(ForgeTier::None) {
                if drop.currency == Currency::Gold {
                    gold += drop.amount;
                }
            }
        }
        assert_eq!(gold, 12);
    }

    #[test]
    fn iron_forge_plus_fifty_percent() {
        let mut clock = ForgeClock::default();
        let mut iron = 0u16;
        for _ in 0..TPS {
            for drop in clock.tick(ForgeTier::Iron) {
                if drop.currency == Currency::Iron {
                    iron += drop.amount;
                }
            }
        }
        assert_eq!(iron, 3);
    }

    #[test]
    fn molten_is_triple_iron() {
        let mut clock = ForgeClock::default();
        let mut iron = 0u16;
        for _ in 0..TPS {
            for drop in clock.tick(ForgeTier::Molten) {
                if drop.currency == Currency::Iron {
                    iron += drop.amount;
                }
            }
        }
        assert_eq!(iron, 6);
    }

    #[test]
    fn diamond_tiers_and_cap() {
        let mut clock = SharedGenClock::default();
        let mut ground = 0u16;
        for _ in 0..DIAMOND_T1 {
            clock.tick_diamond(DiamondTier::I, &mut ground);
        }
        assert_eq!(ground, 1);
        for _ in 0..DIAMOND_T1 * 10 {
            clock.tick_diamond(DiamondTier::I, &mut ground);
        }
        assert_eq!(ground, DIAMOND_CAP_T1);
        assert_eq!(
            DiamondTier::from_tick(GameEvent::DiamondIi.tick()),
            DiamondTier::Ii
        );
        assert_eq!(DiamondTier::Ii.interval(), DIAMOND_T2);
        assert_eq!(DiamondTier::Iii.interval(), DIAMOND_T3);
        assert_eq!(DiamondTier::Iii.cap(), 8);
    }

    #[test]
    fn emerald_tiers() {
        assert_eq!(EmeraldTier::I.interval(), EMERALD_T1);
        assert_eq!(EmeraldTier::Ii.interval(), EMERALD_T2);
        assert_eq!(EmeraldTier::Iii.interval(), EMERALD_T3);
        let mut clock = SharedGenClock::default();
        let mut ground = 0u16;
        for _ in 0..EMERALD_T1 {
            clock.tick_emerald(EmeraldTier::I, &mut ground);
        }
        assert_eq!(ground, 1);
    }

    #[test]
    fn forge_splitting() {
        let drops = [SpawnDrop {
            currency: Currency::Iron,
            amount: 1,
        }];
        let mut gi = 0;
        let mut gg = 0;
        let mut ge = 0;
        let split = split_or_ground(&drops, 3, &mut gi, &mut gg, &mut ge);
        assert_eq!(split.len(), 3);
        assert_eq!(gi, 0);
        let none = split_or_ground(&drops, 0, &mut gi, &mut gg, &mut ge);
        assert!(none.is_empty());
        assert_eq!(gi, 1);
    }

    #[test]
    fn ground_caps() {
        let drops = vec![
            SpawnDrop {
                currency: Currency::Iron,
                amount: 1,
            };
            80
        ];
        let mut gi = 0;
        let mut gg = 0;
        let mut ge = 0;
        split_or_ground(&drops, 0, &mut gi, &mut gg, &mut ge);
        assert_eq!(gi, IRON_CAP);
    }
}
