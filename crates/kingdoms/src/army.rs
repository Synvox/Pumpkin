//! Army size for the war clock, `/kingdom army`, and the live-body budget.
//!
//! `/kingdom army 200` fields 200 raiders and 200 extra defenders in one
//! siege. Env `KINGDOMS_ARMY_SIZE` (alias `KINGDOMS_WAR_CLOCK_SIZE`) is the
//! default until a command or persist overlay sets it.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::abstract_combat::DEFAULT_BODY_BUDGET;

/// Smallest `/kingdom army` / raid size.
pub const MIN_ARMY: u16 = 1;
/// Hard cap matching `/raid start`.
pub const MAX_ARMY: u16 = 400;
/// Default war-clock raid size when nothing else is set.
pub const DEFAULT_ARMY: u16 = 24;
/// Packed-siege threshold (spawn rates, 128-block sim, finite restock).
///
/// Smaller fights keep master's default rates and 64-block sim range.
pub const LARGE_ARMY: u16 = 100;
/// Extra live slots on top of `2 * army` so a garrison still fits.
pub const BUDGET_SLACK: usize = 80;

const UNSET: u32 = 0;
const DEFENDERS_UNSET: u32 = u32::MAX;

static SIZE: AtomicU32 = AtomicU32::new(UNSET);
static DEFENDERS: AtomicU32 = AtomicU32::new(DEFENDERS_UNSET);

/// Clamp a requested army size into `1..=400`.
#[must_use]
pub const fn clamp_size(n: u16) -> u16 {
    if n < MIN_ARMY {
        MIN_ARMY
    } else if n > MAX_ARMY {
        MAX_ARMY
    } else {
        n
    }
}

/// Set the process-wide army. `defenders == size` is an N vs N fight.
/// `defenders == 0` keeps the standing garrison (no extra bodies).
pub fn set_army(size: u16, defenders: u16) {
    SIZE.store(u32::from(clamp_size(size)), Ordering::Relaxed);
    DEFENDERS.store(u32::from(defenders.min(MAX_ARMY)), Ordering::Relaxed);
}

/// Clear a command overlay so env / defaults apply again.
pub fn clear_army() {
    SIZE.store(UNSET, Ordering::Relaxed);
    DEFENDERS.store(DEFENDERS_UNSET, Ordering::Relaxed);
}

/// Raiders the war clock and `/kingdom join` front will field.
#[must_use]
pub fn army_size() -> u16 {
    let overlay = SIZE.load(Ordering::Relaxed);
    if overlay != UNSET {
        return clamp_size(overlay as u16);
    }
    env_u16("KINGDOMS_ARMY_SIZE")
        .or_else(|| env_u16("KINGDOMS_WAR_CLOCK_SIZE"))
        .map_or(DEFAULT_ARMY, clamp_size)
}

/// Extra defenders spawned for an N vs N fight. `0` keeps the standing garrison.
#[must_use]
pub fn army_defenders() -> u16 {
    let overlay = DEFENDERS.load(Ordering::Relaxed);
    if overlay != DEFENDERS_UNSET {
        return (overlay as u16).min(MAX_ARMY);
    }
    env_u16("KINGDOMS_ARMY_DEFENDERS")
        .or_else(|| env_u16("KINGDOMS_WAR_CLOCK_DEFENDERS"))
        .unwrap_or(0)
        .min(MAX_ARMY)
}

/// True when a command (not env) set the army.
#[must_use]
pub fn army_overridden() -> bool {
    SIZE.load(Ordering::Relaxed) != UNSET
}

/// Live-body cap: env, default 240, or enough room for the configured army.
#[must_use]
pub fn live_budget() -> usize {
    live_budget_for(army_size(), army_defenders())
}

/// Live-body cap that also fits an explicit raid spec.
#[must_use]
pub fn live_budget_for(raiders: u16, defenders: u16) -> usize {
    let env = std::env::var("KINGDOMS_BODY_BUDGET")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &usize| *n > 0)
        .unwrap_or(DEFAULT_BODY_BUDGET);
    let need = usize::from(raiders)
        .saturating_add(usize::from(defenders))
        .saturating_add(BUDGET_SLACK);
    env.max(need).max(DEFAULT_BODY_BUDGET)
}

/// Soldiers spawned per town this tick. Larger armies fill faster without a hitch.
#[must_use]
pub fn spawn_batch() -> u32 {
    spawn_batch_for(army_size())
}

/// Process-wide spawn cap this tick.
#[must_use]
pub fn spawn_world_cap() -> u32 {
    spawn_world_cap_for(army_size())
}

/// Spawn batch for an explicit army size (tests and [`live_budget_for`]).
#[must_use]
pub const fn spawn_batch_for(size: u16) -> u32 {
    if size >= LARGE_ARMY { 8 } else { 3 }
}

/// World spawn cap for an explicit army size.
#[must_use]
pub const fn spawn_world_cap_for(size: u16) -> u32 {
    if size >= LARGE_ARMY { 16 } else { 12 }
}

/// Replacement raiders a large siege may still field after the planned waves.
/// Default-size raids leave this at 0 and keep the existing soak refill.
#[must_use]
pub const fn siege_reserve(raiders: u16) -> u16 {
    if raiders >= LARGE_ARMY { raiders } else { 0 }
}

fn env_u16(key: &str) -> Option<u16> {
    std::env::var(key)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n: &u16| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    static TEST_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn clamp_and_budget_fit_200v200() {
        assert_eq!(clamp_size(0), 1);
        assert_eq!(clamp_size(401), 400);
        assert_eq!(clamp_size(200), 200);
        let budget = live_budget_for(200, 200);
        assert!(budget >= 480, "budget {budget}");
        assert!(budget >= DEFAULT_BODY_BUDGET);
        let small = live_budget_for(24, 0);
        assert_eq!(small, DEFAULT_BODY_BUDGET);
        assert_eq!(spawn_batch_for(24), 3);
        assert_eq!(spawn_world_cap_for(24), 12);
        assert_eq!(spawn_batch_for(200), 8);
        assert_eq!(spawn_world_cap_for(200), 16);
        assert_eq!(siege_reserve(24), 0);
        assert_eq!(siege_reserve(200), 200);
    }

    #[test]
    fn overlay_sets_n_vs_n() {
        let _guard = TEST_LOCK
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        clear_army();
        set_army(200, 200);
        assert_eq!(army_size(), 200);
        assert_eq!(army_defenders(), 200);
        assert!(army_overridden());
        assert_eq!(spawn_batch(), 8);
        assert_eq!(spawn_world_cap(), 16);
        set_army(200, 0);
        assert_eq!(army_defenders(), 0);
        clear_army();
        assert!(!army_overridden());
        assert_eq!(spawn_batch(), 3);
        assert_eq!(spawn_world_cap(), 12);
    }
}
