//! Headless 4v4v4v4 match used by tests, CI, and `bedwars-sim`.

use std::path::Path;
use std::time::Instant;

use crate::config::{BedwarsConfig, BotDifficulty, BotFillMode};
use crate::game::{BwMatch, LogKind, MatchLog, MatchPhase, UpgradeKind};
use crate::map::{self, MapConfig};
use crate::team::TeamColor;
use crate::timeline::GameEvent;
use crate::upgrades::{ForgeTier, TeamUpgrades};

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
    let report = run_full_match(SimSpec {
        map: "builtin".to_string(),
        maps_dir: Path::new("bedwars-maps").to_path_buf(),
        difficulty,
        seed: 0,
        max_ticks,
    });
    SimReport {
        ticks: report.ticks,
        winner: report.winner,
        bots: report.bots,
        iron_collected: report.iron_collected,
        items_bought: report.shop_buys > 0,
        blocks_placed: report.blocks_placed,
        beds_broken: report.beds_broken,
        fights: report.kills > 0 || report.deaths > 0,
        p50_ns: report.p50_ns,
        p95_ns: report.p95_ns,
    }
}

#[derive(Debug, Clone)]
pub struct SimSpec {
    pub map: String,
    pub maps_dir: std::path::PathBuf,
    pub difficulty: BotDifficulty,
    pub seed: u64,
    pub max_ticks: u64,
}

#[derive(Debug, Clone)]
pub struct TeamSummary {
    pub team: TeamColor,
    pub alive: usize,
    pub bed_alive: bool,
    pub kills: u32,
    pub final_kills: u32,
    pub deaths: u32,
    pub void_deaths: u32,
    pub beds: u32,
    pub blocks_placed: u32,
    pub shop_buys: u32,
    pub upgrades: String,
}

#[derive(Debug, Clone)]
pub struct FullReport {
    pub map_name: String,
    pub map_source: String,
    pub difficulty: BotDifficulty,
    pub seed: u64,
    pub ticks: u64,
    pub wall_ms: u128,
    pub phase: MatchPhase,
    pub winner: Option<TeamColor>,
    pub bots: usize,
    pub iron_collected: u32,
    pub shop_buys: u32,
    pub blocks_placed: usize,
    pub beds_broken: u32,
    pub kills: u32,
    pub deaths: u32,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub log: Vec<MatchLog>,
    pub teams: Vec<TeamSummary>,
    pub hit_bed_destruction: bool,
    pub hit_sudden_death: bool,
    pub hit_game_end: bool,
    pub beds_in_arena: [bool; 4],
    pub positions: Vec<String>,
}

/// Run until a winner, Game End, or `max_ticks`.
pub fn run_full_match(spec: SimSpec) -> FullReport {
    let maps_dir = spec.maps_dir.clone();
    let (map, arena, map_source) = load_sim_map(&spec.map, &maps_dir);
    let map_name = map.name.clone();
    let mut cfg = BedwarsConfig::default();
    cfg.bot_fill = BotFillMode::Fill;
    cfg.bot_difficulty = spec.difficulty;
    cfg.auto_fill_bots = true;
    cfg.map = spec.map.clone();
    let mut m = BwMatch::new(map, arena, cfg);
    m.seed = spec.seed;
    m.start();
    let beds_in_arena = TeamColor::ALL.map(|team| {
        let bed = m.map.team(team).bed.block();
        m.arena.get(bed).is_bed() || m.arena.get((bed.0, bed.1, bed.2 - 1)).is_bed()
    });
    let bots = m.players.iter().filter(|p| p.bot).count();
    let cap = spec.max_ticks.max(1);
    let mut samples = Vec::with_capacity(cap.min(60_001) as usize);
    let wall = Instant::now();
    for _ in 0..cap {
        if m.phase == MatchPhase::Ended {
            break;
        }
        let t0 = Instant::now();
        m.tick_once();
        samples.push(t0.elapsed().as_nanos() as u64);
    }
    let wall_ms = wall.elapsed().as_millis();
    samples.sort_unstable();
    let hit_bed_destruction = m
        .log
        .iter()
        .any(|e| matches!(e.kind, LogKind::Timeline(GameEvent::BedDestruction)));
    let hit_sudden_death = m
        .log
        .iter()
        .any(|e| matches!(e.kind, LogKind::Timeline(GameEvent::SuddenDeath)));
    let hit_game_end = m
        .log
        .iter()
        .any(|e| matches!(e.kind, LogKind::Timeline(GameEvent::GameEnd)));
    let teams = TeamColor::ALL
        .iter()
        .copied()
        .map(|team| summarize_team(&m, team))
        .collect();
    FullReport {
        map_name,
        map_source: map_source.to_string(),
        difficulty: spec.difficulty,
        seed: spec.seed,
        ticks: m.tick,
        wall_ms,
        phase: m.phase,
        winner: m.winner,
        bots,
        iron_collected: m.iron_spawned,
        shop_buys: m.players.iter().map(|p| p.shop_buys).sum(),
        blocks_placed: m.arena.player_placed.len(),
        beds_broken: m.players.iter().map(|p| p.beds).sum(),
        kills: m.players.iter().map(|p| p.kills).sum(),
        deaths: m.players.iter().map(|p| p.deaths).sum(),
        p50_ns: percentile(&samples, 50),
        p95_ns: percentile(&samples, 95),
        log: m.log,
        teams,
        hit_bed_destruction,
        hit_sudden_death,
        hit_game_end,
        beds_in_arena,
        positions: m
            .players
            .iter()
            .map(|p| {
                format!(
                    "{} {} {} ({:.1},{:.1},{:.1}) life={:?}",
                    p.name,
                    p.role.name(),
                    p.team.name(),
                    p.x,
                    p.y,
                    p.z,
                    p.life
                )
            })
            .collect(),
    }
}

fn load_sim_map(name: &str, maps_dir: &Path) -> (MapConfig, crate::arena::Arena, &'static str) {
    let key = name.trim().to_ascii_lowercase();
    if key == "builtin" || key == "fallback" {
        let (map, arena) = map::builtin_map("builtin");
        return (map, arena, "builtin compact arena");
    }
    let dir = maps_dir.join(&key);
    let (map, arena) = map::resolve_map(name, maps_dir);
    let has_mca = std::fs::read_dir(dir.join("region"))
        .ok()
        .is_some_and(|entries| {
            entries.flatten().any(|e| {
                e.path()
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("mca"))
            })
        });
    let source = if has_mca {
        "fetched Hypixel Anvil world"
    } else if MapConfig::bundled(&key).is_some() {
        "bundled map.toml layout (no .mca overlay)"
    } else {
        "generated layout"
    };
    (map, arena, source)
}

fn summarize_team(m: &BwMatch, team: TeamColor) -> TeamSummary {
    let members: Vec<_> = m.players.iter().filter(|p| p.team == team).collect();
    TeamSummary {
        team,
        alive: m.team_alive(team),
        bed_alive: m.teams[team.id() as usize].bed_alive,
        kills: members.iter().map(|p| p.kills).sum(),
        final_kills: members.iter().map(|p| p.final_kills).sum(),
        deaths: members.iter().map(|p| p.deaths).sum(),
        void_deaths: members.iter().map(|p| p.void_deaths).sum(),
        beds: members.iter().map(|p| p.beds).sum(),
        blocks_placed: members.iter().map(|p| p.blocks_placed).sum(),
        shop_buys: members.iter().map(|p| p.shop_buys).sum(),
        upgrades: format_upgrades(&m.teams[team.id() as usize].upgrades),
    }
}

fn format_upgrades(up: &TeamUpgrades) -> String {
    let mut parts = Vec::new();
    if up.sharpness {
        parts.push("Sharpness".to_string());
    }
    if up.protection > 0 {
        parts.push(format!("Prot {}", up.protection));
    }
    if up.maniac_miner > 0 {
        parts.push(format!("Miner {}", up.maniac_miner));
    }
    if up.forge != ForgeTier::None {
        parts.push(up.forge.name().to_string());
    }
    if up.heal_pool {
        parts.push("Heal Pool".to_string());
    }
    if up.dragon_buff {
        parts.push("Dragon Buff".to_string());
    }
    let traps = up.traps.len();
    if traps > 0 {
        parts.push(format!("{traps} trap(s) queued"));
    }
    if parts.is_empty() {
        "none".to_string()
    } else {
        parts.join(", ")
    }
}

#[must_use]
pub fn format_clock(ticks: u64) -> String {
    let s = ticks / 20;
    format!("{}:{:02}", s / 60, s % 60)
}

#[must_use]
pub fn format_log(entry: &MatchLog) -> String {
    let clock = format_clock(entry.tick);
    match &entry.kind {
        LogKind::BedDestroyed { team, by } => {
            format!("{clock}  {} bed destroyed by {by}", team.name())
        }
        LogKind::FinalKill { name, team, reason } => {
            format!("{clock}  {name} ({}) final killed ({reason})", team.name())
        }
        LogKind::TeamEliminated { team } => {
            format!("{clock}  {} eliminated", team.name())
        }
        LogKind::Timeline(event) => format!("{clock}  {}", event.name()),
        LogKind::Upgrade { team, kind } => {
            format!("{clock}  {} bought {}", team.name(), upgrade_name(*kind))
        }
        LogKind::Win { team } => format!("{clock}  {} wins", team.name()),
    }
}

fn upgrade_name(kind: UpgradeKind) -> &'static str {
    match kind {
        UpgradeKind::Sharpness => "Sharpened Swords",
        UpgradeKind::Protection => "Reinforced Armor",
        UpgradeKind::ManiacMiner => "Maniac Miner",
        UpgradeKind::Forge => "Forge",
        UpgradeKind::HealPool => "Heal Pool",
        UpgradeKind::DragonBuff => "Dragon Buff",
        UpgradeKind::Trap(_) => "Trap",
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

    #[test]
    fn anvil_dreamgrove_gens_are_above_void() {
        let dir = Path::new("/tmp/bedwars-maps");
        if !dir.join("dreamgrove/region").is_dir() {
            return;
        }
        let (map, arena, source) = load_sim_map("dreamgrove", dir);
        assert!(source.contains("Anvil"), "{source}");
        for d in &map.diamonds {
            assert!(
                d.y > f64::from(arena.void_y) + 1.0,
                "diamond {d:?} in void {}",
                arena.void_y
            );
            let p = d.block();
            assert!(
                arena.floor_y(p.0, p.2, p.1, 4, 2).is_some(),
                "diamond pad missing at {p:?}"
            );
        }
    }
}
