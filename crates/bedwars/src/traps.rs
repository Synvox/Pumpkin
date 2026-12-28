//! Queued base traps (up to 3) with Hypixel 4v4v4v4 diamond costs.

use crate::catalog::Price;

/// One of the four Hypixel traps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TrapKind {
    ItsATrap,
    CounterOffensive,
    Alarm,
    MinerFatigue,
}

impl TrapKind {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::ItsATrap => "It's a Trap!",
            Self::CounterOffensive => "Counter-Offensive Trap",
            Self::Alarm => "Alarm Trap",
            Self::MinerFatigue => "Miner Fatigue Trap",
        }
    }

    /// Blindness + slowness duration for It's a Trap! (ticks).
    #[must_use]
    pub const fn its_a_trap_ticks(self) -> u32 {
        160
    }

    #[must_use]
    pub const fn miner_fatigue_ticks(self) -> u32 {
        200
    }

    #[must_use]
    pub const fn counter_ticks(self) -> u32 {
        300
    }
}

/// Triggered trap effect applied to an enemy (or defenders).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrapTrigger {
    ItsATrap { blindness_slowness_ticks: u32 },
    CounterOffensive { speed_jump_ticks: u32 },
    Alarm { reveal_invis: bool },
    MinerFatigue { ticks: u32 },
}

/// FIFO queue of up to three traps. Costs 1 / 2 / 4 diamonds.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrapQueue {
    slots: Vec<TrapKind>,
}

impl TrapQueue {
    pub const MAX: usize = 3;
    pub const COSTS: [u16; 3] = [1, 2, 4];

    #[must_use]
    pub fn len(&self) -> usize {
        self.slots.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    #[must_use]
    pub fn is_full(&self) -> bool {
        self.slots.len() >= Self::MAX
    }

    #[must_use]
    pub fn next_price(&self) -> Option<Price> {
        Self::COSTS
            .get(self.slots.len())
            .copied()
            .map(Price::diamond)
    }

    pub fn push(&mut self, kind: TrapKind) -> bool {
        if self.is_full() {
            return false;
        }
        self.slots.push(kind);
        true
    }

    pub fn trigger_next(&mut self) -> Option<TrapTrigger> {
        if self.slots.is_empty() {
            return None;
        }
        let kind = self.slots.remove(0);
        Some(match kind {
            TrapKind::ItsATrap => TrapTrigger::ItsATrap {
                blindness_slowness_ticks: kind.its_a_trap_ticks(),
            },
            TrapKind::CounterOffensive => TrapTrigger::CounterOffensive {
                speed_jump_ticks: kind.counter_ticks(),
            },
            TrapKind::Alarm => TrapTrigger::Alarm { reveal_invis: true },
            TrapKind::MinerFatigue => TrapTrigger::MinerFatigue {
                ticks: kind.miner_fatigue_ticks(),
            },
        })
    }

    #[must_use]
    pub fn queued(&self) -> &[TrapKind] {
        &self.slots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn queue_costs_and_trigger() {
        let mut q = TrapQueue::default();
        assert_eq!(q.next_price(), Some(Price::diamond(1)));
        assert!(q.push(TrapKind::ItsATrap));
        assert_eq!(q.next_price(), Some(Price::diamond(2)));
        assert!(q.push(TrapKind::Alarm));
        assert_eq!(q.next_price(), Some(Price::diamond(4)));
        assert!(q.push(TrapKind::MinerFatigue));
        assert!(q.next_price().is_none());
        assert!(!q.push(TrapKind::CounterOffensive));
        let first = q.trigger_next().unwrap();
        assert!(matches!(first, TrapTrigger::ItsATrap { .. }));
        assert_eq!(q.len(), 2);
        assert_eq!(q.next_price(), Some(Price::diamond(4)));
    }
}
