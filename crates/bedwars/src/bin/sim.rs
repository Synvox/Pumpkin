//! Headless 4v4v4v4 bot match reporter.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::io::Write;
use std::path::PathBuf;

use pumpkin_bedwars::config::BotDifficulty;
use pumpkin_bedwars::sim::{self, SimSpec};
use pumpkin_bedwars::timeline::GameEvent;

fn main() {
    let mut map = "dreamgrove".to_string();
    let mut maps_dir = PathBuf::from("bedwars-maps");
    let mut difficulty = BotDifficulty::Normal;
    let mut seed = 1u64;
    let mut max_ticks = GameEvent::GameEnd.tick() + 20;
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--map" => {
                if let Some(v) = args.get(i + 1) {
                    map.clone_from(v);
                    i += 1;
                }
            }
            "--maps-dir" => {
                if let Some(v) = args.get(i + 1) {
                    maps_dir = PathBuf::from(v);
                    i += 1;
                }
            }
            "--seed" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                    seed = v;
                    i += 1;
                }
            }
            "--difficulty" => {
                if let Some(v) = args.get(i + 1).and_then(|s| BotDifficulty::parse(s)) {
                    difficulty = v;
                    i += 1;
                }
            }
            "--max-ticks" => {
                if let Some(v) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                    max_ticks = v;
                    i += 1;
                }
            }
            other => {
                let _ = writeln!(std::io::stderr(), "unknown arg {other}");
            }
        }
        i += 1;
    }

    let report = sim::run_full_match(SimSpec {
        map,
        maps_dir,
        difficulty,
        seed,
        max_ticks,
    });
    print_report(&report);
}

fn print_report(report: &sim::FullReport) {
    let mut out = std::io::stdout();
    let clock = sim::format_clock(report.ticks);
    let winner = report
        .winner
        .map_or_else(|| "none".to_string(), |t| t.name().to_string());
    let _ = writeln!(
        out,
        "map={} ({}) difficulty={:?} seed={}",
        report.map_name, report.map_source, report.difficulty, report.seed
    );
    let _ = writeln!(
        out,
        "winner={winner} duration={clock} ticks={} wall_ms={} phase={:?}",
        report.ticks, report.wall_ms, report.phase
    );
    let _ = writeln!(
        out,
        "bots={} iron={} shop_buys={} blocks={} beds_broken={} kills={} deaths={}",
        report.bots,
        report.iron_collected,
        report.shop_buys,
        report.blocks_placed,
        report.beds_broken,
        report.kills,
        report.deaths
    );
    let _ = writeln!(
        out,
        "p50_ns={} p95_ns={} bed_destruction={} sudden_death={} game_end={} beds_in_arena={:?}",
        report.p50_ns,
        report.p95_ns,
        report.hit_bed_destruction,
        report.hit_sudden_death,
        report.hit_game_end,
        report.beds_in_arena
    );
    let _ = writeln!(out, "timeline:");
    for entry in &report.log {
        let _ = writeln!(out, "  {}", sim::format_log(entry));
    }
    let _ = writeln!(out, "positions:");
    for line in &report.positions {
        let _ = writeln!(out, "  {line}");
    }
    let _ = writeln!(out, "teams:");
    for team in &report.teams {
        let _ = writeln!(
            out,
            "  {} alive={} bed={} kills={} final={} deaths={} void={} beds={} blocks={} shop={} upgrades={}",
            team.team.name(),
            team.alive,
            team.bed_alive,
            team.kills,
            team.final_kills,
            team.deaths,
            team.void_deaths,
            team.beds,
            team.blocks_placed,
            team.shop_buys,
            team.upgrades
        );
    }
}
