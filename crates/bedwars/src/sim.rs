//! Headless 4v4v4v4 match used by tests and CI.

use std::time::Instant;

use crate::config::{BedwarsConfig, BotDifficulty, BotFillMode};
use crate::game::{BwMatch, MatchPhase};
use crate::map::builtin_map;

#[derive(Debug, Clone)]
pub struct SimReport {
    pub ticks: u64,
    pub winner: Option<crate::team::TeamColor>,
    pub bots: usize,
    pub iron_collected: u32,
    pub items_bought: bool,
    pub blocks_placed: usize,
    pub beds_broken: u32,
    pub fights: bool,
    pub p50_ns: u64,
    pub p95_ns: u64,
}

/// Run a full bot match on the compact builtin arena.
pub fn run_bot_match(max_ticks: u64, difficulty: BotDifficulty) -> SimReport {
    let (map, arena) = builtin_map("sim");
    let mut cfg = BedwarsConfig::default();
    cfg.bot_fill = BotFillMode::Fill;
    cfg.bot_difficulty = difficulty;
    cfg.auto_fill_bots = true;
    let mut m = BwMatch::new(map, arena, cfg);
    m.start();
    let bots = m.players.iter().filter(|p| p.bot).count();
    let mut samples = Vec::with_capacity(max_ticks as usize);
    for _ in 0..max_ticks {
        if m.phase == MatchPhase::Ended {
            break;
        }
        let t0 = Instant::now();
        m.tick_once();
        samples.push(t0.elapsed().as_nanos() as u64);
    }
    samples.sort_unstable();
    let p50 = percentile(&samples, 50);
    let p95 = percentile(&samples, 95);
    let iron_collected = m.iron_spawned;
    let items_bought = m.players.iter().any(|p| {
        p.inv.wool > 0
            || p.inv.stone_sword > 0
            || p.inv.end_stone > 0
            || p.inv.armor != crate::catalog::ArmorTier::Leather
    });
    let beds_broken = m.players.iter().map(|p| p.beds).sum();
    let fights = m.players.iter().any(|p| p.kills > 0 || p.deaths > 0);
    SimReport {
        ticks: m.tick,
        winner: m.winner,
        bots,
        iron_collected,
        items_bought,
        blocks_placed: m.arena.player_placed.len(),
        beds_broken,
        fights,
        p50_ns: p50,
        p95_ns: p95,
    }
}

fn percentile(sorted: &[u64], p: u8) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let idx = ((sorted.len() - 1) * usize::from(p)) / 100;
    sorted[idx]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_bots_play() {
        let report = run_bot_match(4_000, BotDifficulty::Hard);
        assert_eq!(report.bots, 16);
        assert!(report.iron_collected > 0, "bots should collect iron");
        assert!(report.items_bought, "bots should buy from the shop");
        assert!(
            report.blocks_placed > 0,
            "bots should place bridges or defenses"
        );
        assert!(
            report.fights || report.beds_broken > 0 || report.winner.is_some(),
            "match should see combat, beds, or a winner"
        );
        eprintln!(
            "headless 4v4v4v4: ticks={} iron={} bought={} placed={} beds={} fights={} winner={:?} p50={}ns p95={}ns",
            report.ticks,
            report.iron_collected,
            report.items_bought,
            report.blocks_placed,
            report.beds_broken,
            report.fights,
            report.winner,
            report.p50_ns,
            report.p95_ns
        );
        assert!(
            report.p95_ns < 5_000_000,
            "p95 tick {} ns too slow",
            report.p95_ns
        );
    }
}
