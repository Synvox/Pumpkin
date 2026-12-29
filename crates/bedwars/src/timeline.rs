//! Hypixel 4v4v4v4 event clock.

/// Named match event.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameEvent {
    DiamondIi,
    EmeraldIi,
    DiamondIii,
    EmeraldIii,
    BedDestruction,
    SuddenDeath,
    GameEnd,
}

impl GameEvent {
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::DiamondIi => "Diamond II",
            Self::EmeraldIi => "Emerald II",
            Self::DiamondIii => "Diamond III",
            Self::EmeraldIii => "Emerald III",
            Self::BedDestruction => "Bed Destruction",
            Self::SuddenDeath => "Sudden Death",
            Self::GameEnd => "Game End",
        }
    }

    /// Sidebar label (Hypixel uses "Bed Gone" instead of "Bed Destruction").
    #[must_use]
    pub const fn sidebar_name(self) -> &'static str {
        match self {
            Self::BedDestruction => "Bed Gone",
            other => other.name(),
        }
    }

    /// Tick at which the event fires (20 TPS).
    #[must_use]
    pub const fn tick(self) -> u64 {
        match self {
            Self::DiamondIi => 6 * 60 * 20,
            Self::EmeraldIi => 12 * 60 * 20,
            Self::DiamondIii => 18 * 60 * 20,
            Self::EmeraldIii => 24 * 60 * 20,
            Self::BedDestruction => 30 * 60 * 20,
            Self::SuddenDeath => 40 * 60 * 20,
            Self::GameEnd => 50 * 60 * 20,
        }
    }

    pub const ORDER: [Self; 7] = [
        Self::DiamondIi,
        Self::EmeraldIi,
        Self::DiamondIii,
        Self::EmeraldIii,
        Self::BedDestruction,
        Self::SuddenDeath,
        Self::GameEnd,
    ];
}

/// Next upcoming event and seconds remaining.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NextEvent {
    pub event: GameEvent,
    pub ticks_left: u64,
}

#[must_use]
pub fn next_event(tick: u64) -> Option<NextEvent> {
    GameEvent::ORDER.iter().find_map(|event| {
        let at = event.tick();
        (tick < at).then(|| NextEvent {
            event: *event,
            ticks_left: at - tick,
        })
    })
}

#[must_use]
pub fn events_due(prev_tick: u64, tick: u64) -> Vec<GameEvent> {
    GameEvent::ORDER
        .iter()
        .copied()
        .filter(|e| prev_tick < e.tick() && tick >= e.tick())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hypixel_times() {
        assert_eq!(GameEvent::DiamondIi.tick(), 7200);
        assert_eq!(GameEvent::EmeraldIi.tick(), 14400);
        assert_eq!(GameEvent::DiamondIii.tick(), 21600);
        assert_eq!(GameEvent::EmeraldIii.tick(), 28800);
        assert_eq!(GameEvent::BedDestruction.tick(), 36000);
        assert_eq!(GameEvent::SuddenDeath.tick(), 48000);
        assert_eq!(GameEvent::GameEnd.tick(), 60000);
    }

    #[test]
    fn next_and_due() {
        let n = next_event(0).unwrap();
        assert_eq!(n.event, GameEvent::DiamondIi);
        assert_eq!(n.ticks_left, 7200);
        assert_eq!(events_due(7199, 7200), vec![GameEvent::DiamondIi]);
        assert!(next_event(60_000).is_none());
    }
}
