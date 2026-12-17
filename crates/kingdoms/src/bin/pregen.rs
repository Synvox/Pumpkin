//! Offline planner, determinism check, and PNG renderer.
//!
//! Usage:
//!   cargo run -p pumpkin-kingdoms --bin kingdoms-pregen -- --seed 20261025 --cell 0,0 --out-dir renders

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::too_many_lines
)]
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::env;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use pumpkin_data::Block;
use pumpkin_data::dimension::Dimension;
use pumpkin_kingdoms::chunk_fill::fill_volume_from_chunks_in;
use pumpkin_kingdoms::height::register_world_gen;
use pumpkin_kingdoms::marker;
use pumpkin_kingdoms::plan::{TownPlan, plan_for, plan_from_cache};
use pumpkin_kingdoms::render::{
    hilly_theme_cases, overview_bounds, write_planner_renders, write_region_renders, write_renders,
    write_round37b_renders, write_round38_renders, write_round39_renders, write_round40_renders,
    write_round41_renders, write_round42_renders, write_round42_spacing_renders,
    write_round42_theme_extras, write_round45_renders, write_round45_spacing_renders,
};
use pumpkin_kingdoms::scenes::SceneKind;
use pumpkin_kingdoms::stamp::{MARKER_FLOOR, VolumeSink, fill_volume};
use pumpkin_kingdoms::town::{CELL_SIZE, nearest_town, town_in_cell};
use pumpkin_kingdoms::watertight::{check_floating_fragments, check_town};
use pumpkin_kingdoms::{check_plan_roads, check_plan_roads_with};
use pumpkin_util::world_seed::Seed;
use pumpkin_world::generation::generator::WorldGenerator;
use pumpkin_world::generation::get_world_gen;

fn parse_args() -> Result<Args, String> {
    let mut seed = 20_261_025u64;
    let mut cell_x = 0;
    let mut cell_z = 0;
    let mut out_dir = PathBuf::from("kingdoms-renders");
    let mut all = false;
    let mut planner_only = false;
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--seed" => {
                seed = args
                    .next()
                    .ok_or("missing --seed value")?
                    .parse()
                    .map_err(|_| "invalid --seed")?;
            }
            "--cell" => {
                let value = args.next().ok_or("missing --cell value")?;
                let (x, z) = value.split_once(',').ok_or("expected --cell x,z")?;
                cell_x = x.parse().map_err(|_| "invalid cell x")?;
                cell_z = z.parse().map_err(|_| "invalid cell z")?;
            }
            "--out-dir" | "--out" => {
                out_dir = PathBuf::from(args.next().ok_or("missing --out-dir value")?);
            }
            "--all" => all = true,
            "--planner-only" => planner_only = true,
            "--help" | "-h" => {
                println!(
                    "kingdoms-pregen --seed <u64> --cell <x,z> --out-dir <dir> [--all]\n\
                     Plans a town from seed+cell, checks plan determinism, writes PNG renders."
                );
                return Err(String::new());
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Args {
        seed,
        cell_x,
        cell_z,
        out_dir,
        all,
        planner_only,
    })
}

struct Args {
    seed: u64,
    cell_x: i32,
    cell_z: i32,
    out_dir: PathBuf,
    all: bool,
    planner_only: bool,
}

fn make_gen(seed: u64) -> Arc<WorldGenerator> {
    let boxed = get_world_gen(
        Seed(seed),
        Dimension::OVERWORLD,
        false,
        Vec::new(),
        String::new(),
    );
    let world_gen = Arc::from(boxed);
    register_world_gen(Arc::clone(&world_gen));
    marker::register_hooks(world_gen.extensions());
    world_gen
}

fn render_one(
    seed: u64,
    cell_x: i32,
    cell_z: i32,
    out_dir: &std::path::Path,
    stem: &str,
    planner_only: bool,
) -> bool {
    let world_gen = make_gen(seed);
    let town = town_in_cell(seed, cell_x, cell_z);
    println!(
        "seed {seed} cell ({cell_x},{cell_z}) origin ({}, {}) cell size {CELL_SIZE}",
        town.x, town.z
    );
    let plan_start = Instant::now();
    let plan_a = plan_for(seed, cell_x, cell_z, &world_gen);
    println!("  plan_for {} ms", plan_start.elapsed().as_millis());
    let Some(plan_b) = plan_from_cache(seed, cell_x, cell_z) else {
        eprintln!("plan missing from cache after build");
        return false;
    };
    if plan_a.castle.bounds != plan_b.castle.bounds || plan_a.well != plan_b.well {
        eprintln!("plan mismatch between two cache reads");
        return false;
    }
    let (w, d) = plan_a.castle_footprint();
    println!(
        "  castle {}x{} at {:?} well {:?} palette {:?} lots {}",
        w,
        d,
        plan_a.castle.bounds,
        plan_a.well,
        plan_a.palette,
        plan_a.lots.len()
    );
    if w < 128 || d < 128 {
        eprintln!("castle smaller than 128x128");
        return false;
    }

    let vol_a = fill_volume(&plan_a);
    let vol_b = fill_volume(&plan_b);
    let mut mismatch = 0u32;
    for z in plan_a.bounds.min_z..=plan_a.bounds.max_z {
        for x in plan_a.bounds.min_x..=plan_a.bounds.max_x {
            if vol_a.top(x, z).map(|t| t.1.id) != vol_b.top(x, z).map(|t| t.1.id) {
                mismatch += 1;
            }
        }
    }
    if mismatch != 0 {
        eprintln!("{mismatch} top-block mismatches between two plan fills");
        return false;
    }
    println!("  two plan fills produced the same top blocks");

    let tight = check_town(&plan_a, &vol_a);
    println!("  {}", tight.summary());
    if !tight.ok() {
        for fail in tight.failures() {
            eprintln!(
                "  watertight fail {} cols={} leak={:?} float={} sky={} wall={} seed={:?}",
                fail.name,
                fail.columns,
                fail.leak,
                fail.floating_roofs,
                fail.sky_open,
                fail.wall_roof_gaps,
                fail.seed
            );
        }
        return false;
    }
    let floating = check_floating_fragments(&plan_a, &vol_a);
    for kind in [SceneKind::PillagerStronghold, SceneKind::RuinedCastle] {
        let tag = format!("{kind:?} crop");
        let hits: Vec<_> = floating.iter().filter(|line| line.contains(&tag)).collect();
        if hits.is_empty() {
            println!("  {tag}: no floating fragments");
        } else {
            for line in hits {
                eprintln!("  {line}");
            }
        }
    }
    if floating.is_empty() {
        println!("  no floating fragments");
    } else {
        eprintln!("  floating fragments:");
        for line in &floating {
            eprintln!("    {line}");
        }
        return false;
    }

    let well_ok = vol_a
        .top(plan_a.well.0, plan_a.well.1)
        .is_some_and(|(_, s)| s.id == MARKER_FLOOR.default_state.id || !s.is_air());
    if !well_ok {
        println!("  (well column is built; mossy floor may sit under water)");
    }

    let walk_local = check_plan_roads(&plan_a);
    println!("  walk-test local {}", walk_local.summary());
    if !walk_local.local_ok() {
        eprintln!("{}", walk_local.render());
        return false;
    }

    if seed == 20_261_025 && cell_x == 0 && cell_z == 0 {
        report_castle_sw_andesite(&plan_a, &vol_a);
        if let Err(error) = write_round37b_renders(&plan_a, &vol_a, out_dir, "round37c") {
            eprintln!("round37c render failed: {error}");
            return false;
        }
        if let Err(error) = write_round38_renders(&plan_a, &vol_a, out_dir, "round38") {
            eprintln!("round38 render failed: {error}");
            return false;
        }
        if let Err(error) = write_round39_renders(&plan_a, &vol_a, out_dir, "round39") {
            eprintln!("round39 render failed: {error}");
            return false;
        }
        if let Err(error) = write_round40_renders(&plan_a, &vol_a, out_dir, "round40") {
            eprintln!("round40 render failed: {error}");
            return false;
        }
        if let Err(error) = write_round41_renders(&plan_a, &vol_a, out_dir, "round41") {
            eprintln!("round41 render failed: {error}");
            return false;
        }
        if let Err(error) = write_round42_renders(&plan_a, &vol_a, out_dir, "round42") {
            eprintln!("round42 render failed: {error}");
            return false;
        }
        if let Err(error) = write_round42_theme_extras(out_dir, "round42") {
            eprintln!("round42 extras failed: {error}");
            return false;
        }
        if let Err(error) = write_round42_spacing_renders(&plan_a, &vol_a, out_dir, "round42") {
            eprintln!("round42 spacing failed: {error}");
            return false;
        }
    }

    if let Err(error) = write_planner_renders(&plan_a, out_dir, &format!("{stem}-planner")) {
        eprintln!("planner render failed: {error}");
        return false;
    }
    println!("  wrote planner PNGs");
    let (gx, gz) = plan_a
        .gates
        .iter()
        .find(|gate| gate.kind == pumpkin_kingdoms::info::GateKind::Town)
        .map_or(plan_a.well, |gate| (gate.x, gate.z));
    if let Err(error) = write_region_renders(
        &plan_a,
        &vol_a,
        out_dir,
        &format!("{stem}-spawn"),
        gx,
        gz,
        512,
    ) {
        eprintln!("region render failed: {error}");
        return false;
    }
    println!("  wrote 512x512 aerial/oblique around gate {gx},{gz}");
    if planner_only {
        println!("  (--planner-only, skipped neighbour plan_for and real chunks)");
        return true;
    }
    let neighbor_start = Instant::now();
    let neighbor_arcs: Vec<_> = [(1, 0), (-1, 0), (0, 1), (0, -1)]
        .into_iter()
        .map(|(dx, dz)| plan_for(seed, cell_x + dx, cell_z + dz, &world_gen))
        .collect();
    println!(
        "  neighbour plan_for {} ms",
        neighbor_start.elapsed().as_millis()
    );
    let neighbor_refs: Vec<_> = neighbor_arcs
        .iter()
        .map(std::convert::AsRef::as_ref)
        .collect();
    let walk = check_plan_roads_with(&plan_a, &neighbor_refs);
    println!("  walk-test {}", walk.summary());
    if !walk.local_ok() {
        eprintln!("{}", walk.render());
        return false;
    }
    if !walk.neighbor_paths_fail.is_empty() {
        eprintln!("  neighbour-stitch {}", walk.render());
    }

    println!("  generating real chunks through Features + decorator…");
    let volume = fill_volume_from_chunks_in(&plan_a, &world_gen, overview_bounds(&plan_a));
    if let Err(error) = write_renders(&plan_a, &volume, out_dir, stem) {
        eprintln!("chunk render failed: {error}");
        return false;
    }
    println!(
        "  wrote {}/{stem}-*.png from generated chunks",
        out_dir.display()
    );
    if hilly_theme_cases()
        .iter()
        .any(|&(s, cx, cz)| s == seed && cx == cell_x && cz == cell_z)
    {
        if let Err(error) = write_round45_renders(&plan_a, &volume, out_dir, "round45") {
            eprintln!("round45 render failed: {error}");
            return false;
        }
        if let Err(error) = write_round45_spacing_renders(&plan_a, &volume, out_dir, "round45") {
            eprintln!("round45 spacing failed: {error}");
            return false;
        }
        println!("  wrote round45 hilly-terrain panels");
    }
    let _ = nearest_town(seed, 0, 0);
    true
}

fn report_castle_sw_andesite(plan: &TownPlan, volume: &VolumeSink) {
    let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::RuinedCastle)
    else {
        return;
    };
    let x = scene.rect.min_x;
    let z = scene.rect.max_z;
    let surface = plan.heights.height(x, z);
    let andesite = Block::ANDESITE.default_state.id;
    let mut top = None;
    let mut bottom = None;
    for y in volume.min_y..volume.min_y + volume.sy {
        let Some(state) = volume.get(x, y, z) else {
            continue;
        };
        if state.id != andesite {
            continue;
        }
        bottom = Some(bottom.map_or(y, |b: i32| b.min(y)));
        top = Some(top.map_or(y, |t: i32| t.max(y)));
    }
    match (bottom, top) {
        (Some(bottom), Some(top)) => println!(
            "  castle SW ({x},{z}) terrain_surface={surface} andesite {bottom}..={top} (top < surface: {})",
            top < surface
        ),
        _ => println!("  castle SW ({x},{z}) terrain_surface={surface} no andesite"),
    }
}

fn find_variant_seeds() -> Vec<(u64, i32, i32, String)> {
    // Four towns from the first renders, plus seed 1 cell -4,5: harbour
    // megacity showcase (castle, cathedral, market, harbour, mills).
    vec![
        (20_261_025u64, 0, 0, "plains".to_string()),
        (7, 0, 0, "taiga-hill".to_string()),
        (42, 0, 0, "hillside".to_string()),
        (314_159, 0, 0, "desert".to_string()),
        (1, -4, 5, "harbour".to_string()),
    ]
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(message) => {
            if !message.is_empty() {
                eprintln!("{message}");
                return ExitCode::from(2);
            }
            return ExitCode::SUCCESS;
        }
    };

    let jobs = if args.all {
        find_variant_seeds()
    } else {
        vec![(args.seed, args.cell_x, args.cell_z, "town".to_string())]
    };

    let mut ok = true;
    let mut reports = Vec::new();
    for (seed, cx, cz, label) in jobs {
        let stem = format!("town-{label}-{seed}");
        if render_one(seed, cx, cz, &args.out_dir, &stem, args.planner_only) {
            reports.push(format!("{label} {seed}: watertight + floating ok"));
        } else {
            ok = false;
            reports.push(format!("{label} {seed}: render/watertight failed"));
        }
    }
    let report_path = args.out_dir.join("watertight.txt");
    if let Err(error) = std::fs::write(&report_path, reports.join("\n") + "\n") {
        eprintln!("could not write {}: {error}", report_path.display());
        ok = false;
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}
