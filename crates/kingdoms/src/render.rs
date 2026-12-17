//! Top-down hillshade and isometric voxel renders of a planned town.

use image::{ImageBuffer, Rgb, RgbImage};
use pumpkin_data::map_color::MapColor;
use pumpkin_data::{Block, BlockState};

use crate::buildings::{BuildingKind, Lot, with_lot_theme};
use crate::castle::RoofKind;
use crate::cells::CellKind;
use crate::geom::{Dir, Rect, bresenham, isqrt, rect_chebyshev_gap};
use crate::interior::keep_storey_label;
use crate::palette::{Palette, PaletteKind};
use crate::plan::TownPlan;
use crate::scenes::SceneKind;
use crate::siege::FLAG_MAST_FENCES;
use crate::stamp::{
    BlockSink, GradeReport, VolumeSink, fill_volume, fortress_court_heights, grade_report,
    ridge_floor, stamp_wfc_preview,
};
use crate::wfc::{WfcArchetype, WfcCollapse};

/// Aerial 512×512 plus a ground-level-ish oblique of the same crop.
pub fn write_region_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
    cx: i32,
    cz: i32,
    size: i32,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let half = size / 2;
    let rect = Rect::new(cx - half, cz - half, cx + half - 1, cz + half - 1);
    let aerial = render_topdown_rect(plan, volume, rect);
    let oblique = render_iso(volume, rect.min_x, rect.min_z, rect.max_x, rect.max_z, 2, 1);
    save(&out_dir.join(format!("{stem}-aerial-{size}.png")), &aerial)?;
    save(
        &out_dir.join(format!("{stem}-oblique-{size}.png")),
        &oblique,
    )?;
    let eye = render_eye_level(plan, volume, cx, cz, (0.0, -0.12, 1.0));
    save(&out_dir.join(format!("{stem}-eye-{size}.png")), &eye)?;
    Ok(())
}

/// Planner-only renders (no chunk generation).
pub fn write_planner_renders(
    plan: &TownPlan,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    write_renders(plan, &fill_volume(plan), out_dir, stem)
}

/// Renders a town volume into PNG files under `out_dir`.
pub fn write_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let top = render_topdown(plan, volume);
    let iso = render_iso(
        volume,
        plan.bounds.min_x,
        plan.bounds.min_z,
        plan.bounds.max_x,
        plan.bounds.max_z,
        3,
        1,
    );
    let castle = plan.castle.bounds;
    let castle_iso = render_iso(
        volume,
        castle.min_x - 8,
        castle.min_z - 8,
        castle.max_x + 8,
        castle.max_z + 8,
        6,
        1,
    );
    let (mx, mz) = plan.market.center();
    let street = render_iso(volume, mx - 32, mz - 32, mx + 32, mz + 32, 7, 1);
    let keep = plan.castle.keep.center();
    let bailey = render_iso(
        volume,
        keep.0 - 28,
        keep.1 - 28,
        keep.0 + 28,
        keep.1 + 28,
        7,
        1,
    );
    let (gx, gz) = plan.castle.gatehouse.center();
    let gate = render_iso(volume, gx - 22, gz - 22, gx + 22, gz + 22, 8, 1);
    let skyline = render_iso(
        volume,
        castle.min_x - 4,
        castle.min_z - 4,
        castle.max_x + 4,
        castle.max_z + 4,
        5,
        1,
    );
    save(&out_dir.join(format!("{stem}-topdown.png")), &top)?;
    save(&out_dir.join(format!("{stem}-iso.png")), &iso)?;
    save(&out_dir.join(format!("{stem}-castle.png")), &castle_iso)?;
    save(&out_dir.join(format!("{stem}-street.png")), &street)?;
    let (gx, gz) = plan
        .gates
        .iter()
        .find(|g| g.kind == crate::info::GateKind::Town)
        .map_or(plan.well, |g| (g.x, g.z));
    let keep_c = plan.castle.keep.center();
    let look_keep = (f64::from(keep_c.0 - gx), 0.05, f64::from(keep_c.1 - gz));
    let look_out = (-look_keep.0, -0.08, -look_keep.2);
    save(
        &out_dir.join(format!("{stem}-eye-gate.png")),
        &render_eye_level(plan, volume, gx, gz, look_keep),
    )?;
    save(
        &out_dir.join(format!("{stem}-eye-road.png")),
        &render_eye_level(plan, volume, gx, gz + 24, look_out),
    )?;
    save(&out_dir.join(format!("{stem}-bailey.png")), &bailey)?;
    save(&out_dir.join(format!("{stem}-castle-gate.png")), &gate)?;
    save(
        &out_dir.join(format!("{stem}-castle-skyline.png")),
        &skyline,
    )?;
    for (rot, name) in [(0u8, "se"), (1u8, "sw"), (2u8, "nw"), (3u8, "ne")] {
        save(
            &out_dir.join(format!("{stem}-castle-skyline-{name}.png")),
            &render_iso_view(
                volume,
                keep.0 - 36,
                keep.1 - 36,
                keep.0 + 36,
                keep.1 + 36,
                8,
                1,
                |_, _, _| true,
                Some("Castle skyline · spires, towers, banners"),
                false,
                rot,
            ),
        )?;
    }
    write_cutaways(plan, volume, out_dir, stem)?;
    write_scene_renders(plan, volume, out_dir, stem)?;
    write_flag_renders(plan, volume, out_dir, stem)?;
    Ok(())
}

/// Round 37 review set: aerial plus two obliques of each scene, and cutaways.
pub fn write_round37b_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    save(
        &out_dir.join(format!("{stem}-overview-aerial.png")),
        &render_topdown(plan, volume),
    )?;
    save(
        &out_dir.join(format!("{stem}-overview-iso.png")),
        &render_iso(
            volume,
            plan.bounds.min_x,
            plan.bounds.min_z,
            plan.bounds.max_x,
            plan.bounds.max_z,
            3,
            1,
        ),
    )?;
    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::PillagerStronghold)
    {
        let rect = scene.rect.inflate(8);
        let title = "Pillager stronghold · tall war tower, tents, cages, forge, siege yard";
        save(
            &out_dir.join(format!("{stem}-pillager-stronghold-aerial.png")),
            &render_topdown_rect(plan, volume, rect),
        )?;
        save(
            &out_dir.join(format!("{stem}-pillager-stronghold-close-sw.png")),
            &render_exterior_rot(volume, rect, 2, title, 2),
        )?;
        save(
            &out_dir.join(format!("{stem}-pillager-stronghold-close-ne.png")),
            &render_exterior_rot(volume, rect, 2, title, 3),
        )?;
        if let Some(lot) = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Watchtower && scene.rect.intersects(lot.rect))
        {
            let floor = lot_floor(plan, lot);
            save(
                &out_dir.join(format!("{stem}-stronghold-tower-cutaway.png")),
                &render_room(
                    volume,
                    lot.rect,
                    floor,
                    floor + crate::scenes::WAR_TOWER_H + 2,
                    "Stronghold · war tower interior",
                ),
            )?;
        }
    }
    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::RuinedCastle)
    {
        let rect = scene.rect.inflate(8);
        let title = "Ruined castle · keep, curtain towers, fallen drum, chapel and gatehouse";
        save(
            &out_dir.join(format!("{stem}-ruined-castle-aerial.png")),
            &render_topdown_rect(plan, volume, rect),
        )?;
        save(
            &out_dir.join(format!("{stem}-ruined-castle-close-sw.png")),
            &render_exterior_rot(volume, rect, 2, title, 0),
        )?;
        save(
            &out_dir.join(format!("{stem}-ruined-castle-close-ne.png")),
            &render_exterior_rot(volume, rect, 2, title, 2),
        )?;
        if let Some(lot) = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Outpost && scene.rect.intersects(lot.rect))
        {
            let floor = ridge_floor(plan, lot.rect);
            save(
                &out_dir.join(format!("{stem}-ruined-keep-cutaway.png")),
                &render_room(
                    volume,
                    lot.rect,
                    floor,
                    floor + crate::scenes::RUINED_KEEP_H,
                    "Ruined castle · half-intact keep",
                ),
            )?;
            save(
                &out_dir.join(format!("{stem}-ruined-crypt-cutaway.png")),
                &render_room(
                    volume,
                    lot.rect,
                    floor - 5,
                    floor - 1,
                    "Ruined castle · furnished crypt",
                ),
            )?;
        }
    }
    Ok(())
}

/// Round 38 review set: cathedral city plus street-level roof/material shots.
pub fn write_round38_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    save(
        &out_dir.join(format!("{stem}-overview-aerial.png")),
        &render_topdown(plan, volume),
    )?;
    let (gx, gz) = plan
        .gates
        .iter()
        .find(|gate| gate.kind == crate::info::GateKind::Town)
        .map_or(plan.well, |gate| (gate.x, gate.z));
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-town-road-eye"),
        gx,
        gz,
        "Town road · eye-level from the gate a joining player walks",
    )?;
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-market-street-eye"),
        plan.well.0,
        plan.well.1,
        "Market street · timber, mixed stone and varied roofs",
    )?;
    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::CathedralCity)
    {
        let rect = scene.rect;
        let title = "Cathedral city · walls, streets, market, guild halls, cathedral";
        save(
            &out_dir.join(format!("{stem}-cathedral-city-aerial.png")),
            &render_topdown_rect(plan, volume, rect.inflate(2)),
        )?;
        save(
            &out_dir.join(format!("{stem}-cathedral-city-iso.png")),
            &render_iso_view(
                volume,
                rect.min_x,
                rect.min_z,
                rect.max_x,
                rect.max_z,
                0,
                1,
                |x, _, z| rect.contains(x, z),
                Some(title),
                false,
                0,
            ),
        )?;
        save(
            &out_dir.join(format!("{stem}-cathedral-city-iso-sw.png")),
            &render_iso_view(
                volume,
                rect.min_x,
                rect.min_z,
                rect.max_x,
                rect.max_z,
                0,
                1,
                |x, _, z| rect.contains(x, z),
                Some(title),
                false,
                1,
            ),
        )?;
        let (cx, _) = scene.rect.center();
        let mut gate = (cx, scene.rect.max_z);
        for z in scene.rect.min_z..=scene.rect.max_z {
            for x in scene.rect.min_x..=scene.rect.max_x {
                if plan.occ.kind(x, z) == CellKind::TownGate {
                    gate = (x, z);
                }
            }
        }
        write_eye_level_road(
            plan,
            volume,
            out_dir,
            &format!("{stem}-cathedral-city-gate-eye"),
            gate.0,
            gate.1,
            "Cathedral city gate · eye-level from the road",
        )?;
        let mut nave = None;
        for z in scene.rect.min_z..=scene.rect.max_z {
            for x in scene.rect.min_x..=scene.rect.max_x {
                if plan.occ.kind(x, z) == CellKind::CathedralNave {
                    nave = Some(nave.map_or_else(
                        || crate::geom::Rect::new(x, z, x, z),
                        |rect: crate::geom::Rect| {
                            crate::geom::Rect::new(
                                rect.min_x.min(x),
                                rect.min_z.min(z),
                                rect.max_x.max(x),
                                rect.max_z.max(z),
                            )
                        },
                    ));
                }
            }
        }
        if let Some(nave) = nave {
            let floor = ridge_floor(plan, nave);
            save(
                &out_dir.join(format!("{stem}-cathedral-city-nave-cutaway.png")),
                &render_room(
                    volume,
                    nave,
                    floor,
                    floor + 12,
                    "Cathedral city · nave, pews, altar, chandeliers",
                ),
            )?;
            write_eye_level_road(
                plan,
                volume,
                out_dir,
                &format!("{stem}-cathedral-city-nave-eye"),
                nave.min_x,
                nave.center().1,
                "Cathedral west front · eye-level from the street",
            )?;
        }
    }
    if let Some((rect, ids)) = town_street_cluster(plan) {
        let title = "Town street · mixed stone, gable/hip/cross-gable, dormers";
        let street = render_iso_view(
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            0,
            1,
            |x, _, z| town_street_keep(plan, &ids, rect, x, z),
            Some(title),
            false,
            0,
        );
        save(
            &out_dir.join(format!("{stem}-townhouse-roofs-iso.png")),
            &street,
        )?;
        save(&out_dir.join(format!("{stem}-town-street.png")), &street)?;
    }
    Ok(())
}

/// Round 39 review set: mountain fortress, switchback, gate, hall and mine.
/// Directories that receive round-39 PNGs (repo `artifacts/` plus the cloud store).
#[cfg(test)]
#[must_use]
pub(crate) fn round39_artifact_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = vec![
        std::path::PathBuf::from("/opt/cursor/artifacts"),
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("artifacts"),
    ];
    dirs.retain(|dir| {
        let _ = std::fs::create_dir_all(dir);
        dir.is_dir()
    });
    dirs
}

pub fn write_round39_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::MountainFortress)
    else {
        return Ok(());
    };
    let Some(layout) =
        crate::fortress::layout_for_plan(plan, scene.rect.center().0, scene.rect.center().1)
    else {
        return Ok(());
    };
    let rect = scene.rect.inflate(8);
    let title = "Mountain fortress · ridge curtain, keep, towers, mine";
    save(
        &out_dir.join(format!("{stem}-fortress-aerial.png")),
        &render_topdown_rect(plan, volume, rect),
    )?;
    save(
        &out_dir.join(format!("{stem}-fortress-iso.png")),
        &render_iso_view(
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            0,
            1,
            |x, _, z| rect.contains(x, z),
            Some(title),
            false,
            0,
        ),
    )?;
    save(
        &out_dir.join(format!("{stem}-fortress-iso-sw.png")),
        &render_iso_view(
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            0,
            1,
            |x, _, z| rect.contains(x, z),
            Some(title),
            false,
            1,
        ),
    )?;
    save(
        &out_dir.join(format!("{stem}-fortress-hillside.png")),
        &render_iso_on_terrain(
            plan,
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            Some("Mountain fortress · true surface, no Y slice"),
            0,
        ),
    )?;
    save(
        &out_dir.join(format!("{stem}-fortress-hillside-sw.png")),
        &render_iso_on_terrain(
            plan,
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            Some("Mountain fortress · true surface from the switchback"),
            1,
        ),
    )?;
    let (gx, gz) = layout.gate;
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-fortress-gate-eye"),
        gx,
        gz,
        "Fortress gate · barbican and portcullis from the approach",
    )?;
    let mid_x = (gx + layout.yard.center().0) / 2;
    let mid_z = (gz + layout.yard.center().1) / 2;
    let mut road = (mid_x, mid_z);
    for z in scene.rect.min_z - 40..=scene.rect.max_z + 40 {
        for x in scene.rect.min_x - 40..=scene.rect.max_x + 40 {
            if plan.occ.kind(x, z).is_road_surface()
                && ((x - gx).abs() + (z - gz).abs()) > 8
                && ((x - gx).abs() + (z - gz).abs()) < 48
            {
                road = (x, z);
            }
        }
    }
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-fortress-switchback-eye"),
        road.0,
        road.1,
        "Switchback · 3-wide climb to the mountain fortress",
    )?;
    let hall_floor = ridge_floor(plan, layout.hall);
    save(
        &out_dir.join(format!("{stem}-fortress-hall-cutaway.png")),
        &render_room(
            volume,
            layout.hall,
            hall_floor,
            hall_floor + 10,
            "Fortress · furnished great hall",
        ),
    )?;
    let (ax, az) = layout.adit.center();
    let tunnel_floor = layout.tunnel_y.min(plan.heights.height(ax, az) - 1);
    let mine_rect = layout.adit.inflate(10);
    save(
        &out_dir.join(format!("{stem}-mine-tunnel-cutaway.png")),
        &render_room(
            volume,
            mine_rect,
            tunnel_floor - 1,
            tunnel_floor + 5,
            "Fortress mine · timbered tunnel, rails and ore",
        ),
    )?;
    let keep = (layout.keep.cx, layout.keep.cz);
    let gate_h = plan.heights.height(gx, gz);
    let keep_h = plan.heights.height(keep.0, keep.1);
    save(
        &out_dir.join(format!("{stem}-fortress-elevation-gate-keep.png")),
        &render_ridge_profile(
            plan,
            volume,
            (gx, gz),
            keep,
            &format!(
                "Gate-to-keep elevation · gate y={gate_h} keep y={keep_h} rise={}",
                keep_h - gate_h
            ),
        ),
    )?;
    let mid = ((gx + keep.0) / 2, (gz + keep.1) / 2);
    let (across_a, across_b) = profile_across((gx, gz), keep, mid, 56);
    save(
        &out_dir.join(format!("{stem}-fortress-elevation-across.png")),
        &render_ridge_profile(
            plan,
            volume,
            across_a,
            across_b,
            &format!("Across-ridge elevation · through {mid:?}"),
        ),
    )?;
    if let Some(report) = fortress_court_heights(plan, volume) {
        std::fs::write(
            out_dir.join(format!("{stem}-court-heights.txt")),
            report.render(),
        )?;
        save(
            &out_dir.join(format!("{stem}-court-histogram.png")),
            &render_height_histogram(
                &report.hist,
                &format!(
                    "Court Y histogram · unique={} y={}..{} paved={} natural={}",
                    report.unique, report.y_min, report.y_max, report.paved, report.natural
                ),
            ),
        )?;
    }
    Ok(())
}

/// Directories that receive round review PNGs (repo, cloud, and the agent store).
#[cfg(test)]
#[must_use]
pub(crate) fn round40_artifact_dirs() -> Vec<std::path::PathBuf> {
    artifact_dirs()
}

#[cfg(test)]
#[must_use]
pub(crate) fn round41_artifact_dirs() -> Vec<std::path::PathBuf> {
    artifact_dirs()
}

#[cfg(test)]
fn artifact_dirs() -> Vec<std::path::PathBuf> {
    let mut dirs = vec![
        std::path::PathBuf::from("/opt/cursor/artifacts"),
        std::path::PathBuf::from("/cursor/stores/self/artifacts"),
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("artifacts"),
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join("artifacts"),
    ];
    dirs.retain(|dir| {
        let _ = std::fs::create_dir_all(dir);
        dir.is_dir()
    });
    dirs
}

/// Seeds whose cells sit on real hills, used for terrain-following review.
#[must_use]
pub fn hilly_theme_cases() -> [(u64, i32, i32); 5] {
    [(33, -1, 0), (18, 0, 0), (32, 0, 1), (3, -1, 0), (12, 1, 1)]
}

/// Round 40 review set: bandit war camp aerial, eye-level and tent cutaway.
pub fn write_round40_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::BanditWarCamp)
    else {
        return Ok(());
    };
    let rect = scene.rect.inflate(8);
    let title = "Bandit war camp · palisade, tents, lookout, stolen cart";
    save(
        &out_dir.join(format!("{stem}-aerial.png")),
        &render_topdown_rect(plan, volume, rect),
    )?;
    save(
        &out_dir.join(format!("{stem}-iso.png")),
        &render_exterior_rot(volume, rect, 2, title, 0),
    )?;
    let (gx, gz) = scene.rect.center();
    let mut gate = (gx, gz);
    'gate: for z in scene.rect.min_z..=scene.rect.max_z {
        for x in scene.rect.min_x..=scene.rect.max_x {
            if plan.occ.kind(x, z) == CellKind::PalisadeGate {
                gate = crate::stamp::blob_of(plan, x, z, CellKind::PalisadeGate).center();
                break 'gate;
            }
        }
    }
    let (tx, tz, look) = war_camp_track_eye(plan, scene.rect, gate, 4);
    save(
        &out_dir.join(format!("{stem}-eye-level.png")),
        &render_eye_level(plan, volume, tx, tz, look),
    )?;
    let (near_x, near_z, near_look) = war_camp_track_eye(plan, scene.rect, gate, 3);
    save(
        &out_dir.join(format!("{stem}-gate-eye.png")),
        &render_eye_level(plan, volume, near_x, near_z, near_look),
    )?;
    if let Some(tent) = largest_blob_in(plan, scene.rect, CellKind::WarTent)
        .or_else(|| largest_blob_in(plan, scene.rect, CellKind::Tent))
    {
        let floor = plan.heights.height(tent.center().0, tent.center().1);
        save(
            &out_dir.join(format!("{stem}-tent-cutaway.png")),
            &render_room(
                volume,
                tent,
                floor,
                floor + 8,
                "Bandit war camp · enclosed tent",
            ),
        )?;
    }
    if let Some(lookout) = largest_blob_in(plan, scene.rect, CellKind::WatchPost) {
        let floor = plan.heights.height(lookout.center().0, lookout.center().1);
        save(
            &out_dir.join(format!("{stem}-lookout-cutaway.png")),
            &render_room(
                volume,
                lookout,
                floor,
                floor + 12,
                "Bandit war camp · lookout platform",
            ),
        )?;
    }
    if let Some(fire) = largest_blob_in(plan, scene.rect, CellKind::CampCourt) {
        let floor = plan.heights.height(fire.center().0, fire.center().1);
        save(
            &out_dir.join(format!("{stem}-fire-cutaway.png")),
            &render_room(
                volume,
                fire.inflate(2),
                floor,
                floor + 8,
                "Bandit war camp · fire ring",
            ),
        )?;
    }
    Ok(())
}

/// Round 41 review set: WFC settlement iso, street eye, cutaways, contact sheet.
pub fn write_round41_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let wfc_lots: Vec<&Lot> = plan.lots.iter().filter(|lot| lot.wfc.is_some()).collect();
    let (eye_x, eye_z) = wfc_street_stand(plan, &wfc_lots);
    let crop = Rect::new(eye_x - 22, eye_z - 22, eye_x + 22, eye_z + 22);
    save(
        &out_dir.join(format!("{stem}-iso.png")),
        &render_iso(volume, crop.min_x, crop.min_z, crop.max_x, crop.max_z, 6, 1),
    )?;
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-eye-level"),
        eye_x,
        eye_z,
        "Street · WFC timber houses",
    )?;
    write_wfc_cutaways(out_dir, stem)?;
    write_round41_contact_sheet(out_dir, stem)?;
    Ok(())
}

fn wfc_lot_against_curtain(plan: &TownPlan, lot: &Lot) -> bool {
    for z in lot.rect.min_z - 1..=lot.rect.max_z + 1 {
        for x in lot.rect.min_x - 1..=lot.rect.max_x + 1 {
            if lot.rect.contains(x, z) {
                continue;
            }
            let kind = plan.occ.kind(x, z);
            if kind.is_castle()
                || matches!(
                    kind,
                    CellKind::TownWall
                        | CellKind::TownTower
                        | CellKind::TownGate
                        | CellKind::Palisade
                        | CellKind::PalisadeGate
                )
            {
                return true;
            }
        }
    }
    false
}

fn road_run_len(plan: &TownPlan, x: i32, z: i32) -> i32 {
    let mut best = 1;
    for dir in Dir::ALL {
        let mut n = 1;
        let mut cx = x + dir.dx();
        let mut cz = z + dir.dz();
        while n < 24 && plan.occ.kind(cx, cz).is_road_surface() {
            n += 1;
            cx += dir.dx();
            cz += dir.dz();
        }
        best = best.max(n);
    }
    best
}

fn wfc_street_stand(plan: &TownPlan, lots: &[&Lot]) -> (i32, i32) {
    let mut best: Option<(i32, i32, i32)> = None;
    for open_street in [true, false] {
        for lot in lots {
            if open_street && wfc_lot_against_curtain(plan, lot) {
                continue;
            }
            let (lx, lz) = lot
                .wfc
                .as_ref()
                .and_then(WfcCollapse::door_local)
                .unwrap_or((lot.rect.width() as usize / 2, lot.rect.depth() as usize / 2));
            let door_x = lot.rect.min_x + lx as i32;
            let door_z = lot.rect.min_z + lz as i32;
            let dx = lot.facing.dx();
            let dz = lot.facing.dz();
            for dist in [3, 2, 4, 5, 1, 6, 7, 8] {
                let x = door_x + dx * dist;
                let z = door_z + dz * dist;
                if !plan.occ.kind(x, z).is_road_surface() {
                    continue;
                }
                let mut neighbours = 0;
                for other in lots {
                    if other.id != lot.id && other.rect.inflate(6).intersects(lot.rect) {
                        neighbours += 1;
                    }
                }
                let score = road_run_len(plan, x, z) * 10 + neighbours * 8 - dist;
                match best {
                    Some((best_score, _, _)) if score <= best_score => {}
                    _ => best = Some((score, x, z)),
                }
            }
        }
        if best.is_some() {
            break;
        }
    }
    if let Some((_, x, z)) = best {
        return (x, z);
    }
    for lot in lots {
        for z in lot.rect.min_z - 1..=lot.rect.max_z + 1 {
            for x in lot.rect.min_x - 1..=lot.rect.max_x + 1 {
                if lot.rect.contains(x, z) {
                    continue;
                }
                if plan.occ.kind(x, z).is_road_surface()
                    && Dir::ALL
                        .iter()
                        .any(|dir| lot.rect.contains(x - dir.dx(), z - dir.dz()))
                {
                    return (x, z);
                }
            }
        }
    }
    for z in plan.town.min_z..=plan.town.max_z {
        for x in plan.town.min_x..=plan.town.max_x {
            if plan.occ.kind(x, z).is_road_surface() {
                return (x, z);
            }
        }
    }
    plan.market.center()
}

fn write_wfc_cutaways(out_dir: &std::path::Path, stem: &str) -> std::io::Result<()> {
    let specs = [
        (WfcArchetype::Cottage, PaletteKind::Oak, 11u64),
        (WfcArchetype::Townhouse, PaletteKind::Oak, 55),
        (WfcArchetype::Workshop, PaletteKind::Oak, 77),
    ];
    for (i, &(arch, palette, seed)) in specs.iter().enumerate() {
        let (lot, volume) = stamp_wfc_lot(arch, seed, palette);
        let floor = preview_lot_floor(&lot);
        save(
            &out_dir.join(format!("{stem}-cutaway-{}.png", i + 1)),
            &render_room(
                &volume,
                lot.rect,
                floor,
                floor + lot.wall_h() + lot.rect.width().max(lot.rect.depth()) + 6,
                &format!("WFC {} · furnished interior", arch.label()),
            ),
        )?;
    }
    Ok(())
}

fn stamp_wfc_lot(arch: WfcArchetype, seed: u64, palette: PaletteKind) -> (Lot, VolumeSink) {
    let (w, d) = arch.size();
    let rect = Rect::new(4, 4, 4 + w - 1, 4 + d - 1);
    let kind = arch_building_kind(arch);
    let lot = with_lot_theme(palette.wfc_theme(), || {
        Lot::wfc_new(1, kind, rect, Dir::South, seed, arch)
    });
    let pal = Palette::new(palette);
    let volume = stamp_wfc_preview(&lot, &pal, |x, z| 72 + (x - 4) / 3 + (z - 4) / 4);
    (lot, volume)
}

fn arch_building_kind(arch: WfcArchetype) -> BuildingKind {
    match arch {
        WfcArchetype::Cottage => BuildingKind::Cottage,
        WfcArchetype::Longhouse => BuildingKind::Longhouse,
        WfcArchetype::Townhouse => BuildingKind::Townhouse,
        WfcArchetype::Workshop => BuildingKind::Blacksmith,
        WfcArchetype::Guildhall => BuildingKind::TownHall,
        WfcArchetype::Smokehouse => BuildingKind::Smokehouse,
        WfcArchetype::Bazaar => BuildingKind::Bazaar,
        WfcArchetype::StiltHouse => BuildingKind::StiltHouse,
        WfcArchetype::FishMarket => BuildingKind::FishMarket,
    }
}

fn preview_lot_floor(lot: &Lot) -> i32 {
    if matches!(
        lot.kind,
        BuildingKind::StiltHouse | BuildingKind::FishMarket
    ) {
        return 63 + crate::stamp::STILT_FLOOR_ABOVE_SEA;
    }
    let mut lo = i32::MAX;
    for z in lot.rect.min_z..=lot.rect.max_z {
        for x in lot.rect.min_x..=lot.rect.max_x {
            let y = 72 + (x - 4) / 3 + (z - 4) / 4;
            lo = lo.min(y - y.rem_euclid(2));
        }
    }
    lo.max(64)
}

/// Round 42 review set: one iso and street view per biome theme, interiors, contact sheets.
pub fn write_round42_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let theme = plan.palette.label();
    let lots: Vec<&Lot> = plan.lots.iter().collect();
    let (eye_x, eye_z) = wfc_street_stand(plan, &lots);
    let pad = if plan.palette.is_stilt() { 48 } else { 28 };
    let crop = Rect::new(eye_x - pad, eye_z - pad, eye_x + pad, eye_z + pad);
    save(
        &out_dir.join(format!("{stem}-{theme}-iso.png")),
        &render_iso(volume, crop.min_x, crop.min_z, crop.max_x, crop.max_z, 6, 1),
    )?;
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-{theme}-street"),
        eye_x,
        eye_z,
        &format!("Street · {theme} town"),
    )?;
    if plan.palette.is_stilt() {
        let overview = plan.town.inflate(12);
        save(
            &out_dir.join(format!("{stem}-swamp-overview.png")),
            &render_iso(
                volume,
                overview.min_x,
                overview.min_z,
                overview.max_x,
                overview.max_z,
                0,
                1,
            ),
        )?;
    }
    Ok(())
}

pub fn write_round42_theme_extras(out_dir: &std::path::Path, stem: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let interiors = [
        (
            WfcArchetype::Longhouse,
            PaletteKind::Spruce,
            44u64,
            "Nordic longhouse · furnished stave hall",
        ),
        (
            WfcArchetype::Bazaar,
            PaletteKind::Sandstone,
            66,
            "Moorish bazaar · stalls and well",
        ),
        (
            WfcArchetype::StiltHouse,
            PaletteKind::Mangrove,
            88,
            "Stilt house · mangrove interior",
        ),
    ];
    for (i, &(arch, palette, seed, title)) in interiors.iter().enumerate() {
        let (lot, volume) = stamp_wfc_lot(arch, seed, palette);
        let floor = preview_lot_floor(&lot);
        save(
            &out_dir.join(format!("{stem}-cutaway-{}.png", i + 1)),
            &render_room(
                &volume,
                lot.rect,
                floor,
                floor + lot.wall_h() + lot.rect.width().max(lot.rect.depth()) + 6,
                title,
            ),
        )?;
    }
    write_round42_contact_sheets(out_dir, stem)
}

/// 512×512 top-down (with a 64-block grid) and high iso for spacing review.
pub fn write_round42_spacing_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let theme = plan.palette.label();
    let (cx, cz) = plan.town.center();
    let size = 512;
    let half = size / 2;
    let rect = Rect::new(cx - half, cz - half, cx + half - 1, cz + half - 1);
    let stats = spacing_stats(plan, rect);
    let mut aerial = render_topdown_rect_at(plan, volume, rect, 2);
    overlay_block_grid(&mut aerial, rect, 2, 64);
    let sat = truncate_label(&stats.satellite, 28);
    let legend = format!(
        "{theme} 512  grid 64\nin-town lots {} gap med {} street med {}\nsat {sat}  next town ~2048",
        stats.in_town_lots, stats.in_town_median_gap, stats.in_town_median_street,
    );
    blit_label(&mut aerial, &legend);
    save(
        &out_dir.join(format!("{stem}-{theme}-wide-topdown.png")),
        &aerial,
    )?;
    save(
        &out_dir.join(format!("{stem}-{theme}-wide-iso.png")),
        &render_iso(volume, rect.min_x, rect.min_z, rect.max_x, rect.max_z, 1, 1),
    )?;
    std::fs::write(
        out_dir.join(format!("{stem}-{theme}-spacing.txt")),
        stats.report(),
    )?;
    Ok(())
}

/// Terrain-following review: natural / stamped / cut-fill, high iso, 512 crop.
pub fn write_round45_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let theme = plan.palette.label();
    let crop = plan.town.inflate(48);
    let natural = render_natural_rect(plan, crop, 2);
    let stamped = render_topdown_rect_at(plan, volume, crop, 2);
    let diff = render_cutfill_rect(plan, volume, crop, 2);
    let panel = stitch_panels(
        &[&natural, &stamped, &diff],
        &["natural", "stamped", "cut-fill"],
    );
    save(
        &out_dir.join(format!("{stem}-{theme}-grade-panel.png")),
        &panel,
    )?;
    save(
        &out_dir.join(format!("{stem}-{theme}-iso.png")),
        &render_iso_true_height(
            plan,
            volume,
            crop.min_x,
            crop.min_z,
            crop.max_x,
            crop.max_z,
            Some(&format!("{theme} · high iso on real hills")),
            0,
        ),
    )?;
    let grade = grade_report(plan, volume);
    std::fs::write(
        out_dir.join(format!("{stem}-{theme}-grade.txt")),
        grade_artifact_report(plan, &grade),
    )?;
    let lots: Vec<&Lot> = plan.lots.iter().collect();
    let (eye_x, eye_z) = wfc_street_stand(plan, &lots);
    write_eye_level_road(
        plan,
        volume,
        out_dir,
        &format!("{stem}-{theme}-street"),
        eye_x,
        eye_z,
        &format!("Street · {theme} house bases"),
    )?;
    Ok(())
}

/// 512×512 top-down with a 64-block grid, contours, and spacing legend.
pub fn write_round45_spacing_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    std::fs::create_dir_all(out_dir)?;
    let theme = plan.palette.label();
    let (cx, cz) = plan.town.center();
    let size = 512;
    let half = size / 2;
    let rect = Rect::new(cx - half, cz - half, cx + half - 1, cz + half - 1);
    let stats = spacing_stats(plan, rect);
    let grade = grade_report(plan, volume);
    let mut aerial = render_topdown_rect_at(plan, volume, rect, 2);
    overlay_block_grid(&mut aerial, rect, 2, 64);
    let sat = truncate_label(&stats.satellite, 28);
    let legend = format!(
        "{theme} 512  grid 64  contours 4\nin-town lots {} gap med {} min {} street med {}\nopen {}%  cut/fill {}/{}  slope-rej {}  sat {sat}",
        stats.in_town_lots,
        stats.in_town_median_gap,
        stats.min_gap,
        stats.in_town_median_street,
        grade.open_ground_changed_pct(),
        grade.max_lot_cut,
        grade.max_lot_fill,
        plan.slope_rejects,
    );
    blit_label(&mut aerial, &legend);
    save(
        &out_dir.join(format!("{stem}-{theme}-wide-topdown.png")),
        &aerial,
    )?;
    std::fs::write(
        out_dir.join(format!("{stem}-{theme}-spacing.txt")),
        format!(
            "{}grade\n{}",
            stats.report(),
            grade_artifact_report(plan, &grade)
        ),
    )?;
    Ok(())
}

fn grade_artifact_report(plan: &TownPlan, grade: &GradeReport) -> String {
    format!(
        "theme {}\nslope rejects {}\n{}",
        plan.palette.label(),
        plan.slope_rejects,
        grade.render()
    )
}

struct SpacingStats {
    lots: usize,
    touching: usize,
    gap1: usize,
    min_gap: i32,
    median_gap: i32,
    min_street: i32,
    median_street: i32,
    in_town_lots: usize,
    in_town_touching: usize,
    in_town_touching_pairs: usize,
    in_town_median_gap: i32,
    in_town_p25_gap: i32,
    in_town_median_street: i32,
    in_town_p25_street: i32,
    in_town_min_street: i32,
    hinter_nonscene_touching: usize,
    satellite: String,
}

impl SpacingStats {
    fn report(&self) -> String {
        format!(
            "crop lots {} (touching {} gap1 {})\ncrop building gap median {} min {}\ncrop street width median {} min {}\nin-town lots {} touching {} pairs {} gap median {} p25 {}\nin-town street median {} p25 {} min {}\nhinterland non-scene touching {}\nnearest satellite {}\nneighbouring town is one 2048-block cell away (~900-1600 blocks); this 512 crop shows the town, hinterland, and the nearest hamlet/camp in frame\n",
            self.lots,
            self.touching,
            self.gap1,
            self.median_gap,
            self.min_gap,
            self.median_street,
            self.min_street,
            self.in_town_lots,
            self.in_town_touching,
            self.in_town_touching_pairs,
            self.in_town_median_gap,
            self.in_town_p25_gap,
            self.in_town_median_street,
            self.in_town_p25_street,
            self.in_town_min_street,
            self.hinter_nonscene_touching,
            self.satellite,
        )
    }
}

fn spacing_stats(plan: &TownPlan, crop: Rect) -> SpacingStats {
    let lots: Vec<&Lot> = plan
        .lots
        .iter()
        .filter(|lot| crop.intersects(lot.rect))
        .collect();
    let (touching, gap1, min_gap, median_gap, _) = nearest_gaps(&lots);
    let streets = in_town_street_widths(plan);
    let median_street = percentile(&streets, 50);
    let min_street = streets.first().copied().unwrap_or(0);
    let in_town: Vec<&Lot> = plan
        .lots
        .iter()
        .filter(|lot| plan.town.contains_rect(lot.rect))
        .collect();
    let (in_town_touching, _, _, in_town_median_gap, in_town_p25_gap) = nearest_gaps(&in_town);
    let in_town_touching_pairs = touching_pairs(&in_town);
    SpacingStats {
        lots: lots.len(),
        touching,
        gap1,
        min_gap,
        median_gap,
        min_street,
        median_street,
        in_town_lots: in_town.len(),
        in_town_touching,
        in_town_touching_pairs,
        in_town_median_gap,
        in_town_p25_gap,
        in_town_median_street: percentile(&streets, 50),
        in_town_p25_street: percentile(&streets, 25),
        in_town_min_street: min_street,
        hinter_nonscene_touching: hinter_nonscene_touching(plan),
        satellite: nearest_satellite(plan, crop),
    }
}

fn nearest_gaps(lots: &[&Lot]) -> (usize, usize, i32, i32, i32) {
    let mut gaps = Vec::new();
    let mut touching = 0usize;
    let mut gap1 = 0usize;
    for (i, lot) in lots.iter().enumerate() {
        let mut best = i32::MAX;
        for (j, other) in lots.iter().enumerate() {
            if i == j {
                continue;
            }
            best = best.min(rect_chebyshev_gap(lot.rect, other.rect));
        }
        if best < i32::MAX {
            if best <= 0 {
                touching += 1;
            } else if best == 1 {
                gap1 += 1;
            }
            gaps.push(best);
        }
    }
    gaps.sort_unstable();
    let median = percentile(&gaps, 50);
    let p25 = percentile(&gaps, 25);
    (
        touching,
        gap1,
        gaps.first().copied().unwrap_or(0),
        median,
        p25,
    )
}

fn touching_pairs(lots: &[&Lot]) -> usize {
    let mut n = 0;
    for i in 0..lots.len() {
        for j in (i + 1)..lots.len() {
            if rect_chebyshev_gap(lots[i].rect, lots[j].rect) <= 0 {
                n += 1;
            }
        }
    }
    n
}

fn hinter_nonscene_touching(plan: &TownPlan) -> usize {
    let lots: Vec<&Lot> = plan
        .lots
        .iter()
        .filter(|lot| !plan.town.contains_rect(lot.rect))
        .collect();
    let mut n = 0;
    for i in 0..lots.len() {
        for j in (i + 1)..lots.len() {
            if rect_chebyshev_gap(lots[i].rect, lots[j].rect) > 0 {
                continue;
            }
            if shared_scene(plan, lots[i], lots[j]) {
                continue;
            }
            n += 1;
        }
    }
    n
}

fn shared_scene(plan: &TownPlan, a: &Lot, b: &Lot) -> bool {
    plan.scenes
        .iter()
        .any(|scene| scene.rect.intersects(a.rect) && scene.rect.intersects(b.rect))
}

fn in_town_street_widths(plan: &TownPlan) -> Vec<i32> {
    let mut streets = Vec::new();
    for z in plan.town.min_z..=plan.town.max_z {
        for x in plan.town.min_x..=plan.town.max_x {
            if !plan.occ.kind(x, z).is_road_surface() {
                continue;
            }
            let horiz = road_run(plan, x, z, 1, 0);
            let vert = road_run(plan, x, z, 0, 1);
            streets.push(horiz.min(vert));
        }
    }
    streets.sort_unstable();
    streets
}

fn percentile(sorted: &[i32], pct: usize) -> i32 {
    if sorted.is_empty() {
        return 0;
    }
    let i = (sorted.len() - 1) * pct / 100;
    sorted[i]
}

fn nearest_satellite(plan: &TownPlan, crop: Rect) -> String {
    let mut satellite = "none in 512 crop".to_string();
    let mut best_d = i32::MAX;
    for scene in &plan.scenes {
        if matches!(scene.kind, SceneKind::Plaza | SceneKind::MarketQuarter) {
            continue;
        }
        if !crop.intersects(scene.rect) {
            continue;
        }
        let d = rect_chebyshev_gap(plan.town, scene.rect);
        if d > 0 && d < best_d {
            best_d = d;
            satellite = format!("{} {d}", scene.kind.label());
        }
    }
    satellite
}

fn truncate_label(text: &str, max: usize) -> String {
    if text.len() <= max {
        text.to_string()
    } else {
        format!("{}...", &text[..max.saturating_sub(3)])
    }
}

fn road_run(plan: &TownPlan, x: i32, z: i32, dx: i32, dz: i32) -> i32 {
    let mut n = 1;
    let mut t = 1;
    while plan.occ.kind(x + dx * t, z + dz * t).is_road_surface() {
        n += 1;
        t += 1;
        if t > 48 {
            break;
        }
    }
    t = 1;
    while plan.occ.kind(x - dx * t, z - dz * t).is_road_surface() {
        n += 1;
        t += 1;
        if t > 48 {
            break;
        }
    }
    n
}

fn overlay_block_grid(image: &mut RgbImage, rect: Rect, scale: u32, step: i32) {
    let scale = scale.max(1);
    let w = image.width();
    let h = image.height();
    let color = Rgb([40u8, 44, 52]);
    let mut x = rect.min_x;
    while x <= rect.max_x {
        if (x - rect.min_x) % step == 0 {
            let px = ((x - rect.min_x) as u32).saturating_mul(scale);
            if px < w {
                for y in 0..h {
                    image.put_pixel(px, y, color);
                }
            }
        }
        x += 1;
    }
    let mut z = rect.min_z;
    while z <= rect.max_z {
        if (z - rect.min_z) % step == 0 {
            let py = ((z - rect.min_z) as u32).saturating_mul(scale);
            if py < h {
                for x in 0..w {
                    image.put_pixel(x, py, color);
                }
            }
        }
        z += 1;
    }
}

fn write_round42_contact_sheets(out_dir: &std::path::Path, stem: &str) -> std::io::Result<()> {
    let themes = [
        (
            "timber",
            PaletteKind::Oak,
            [
                WfcArchetype::Cottage,
                WfcArchetype::Townhouse,
                WfcArchetype::Longhouse,
                WfcArchetype::Workshop,
                WfcArchetype::Guildhall,
                WfcArchetype::Cottage,
            ],
        ),
        (
            "nordic",
            PaletteKind::Spruce,
            [
                WfcArchetype::Longhouse,
                WfcArchetype::Smokehouse,
                WfcArchetype::Cottage,
                WfcArchetype::Workshop,
                WfcArchetype::Townhouse,
                WfcArchetype::Guildhall,
            ],
        ),
        (
            "moorish",
            PaletteKind::Sandstone,
            [
                WfcArchetype::Townhouse,
                WfcArchetype::Bazaar,
                WfcArchetype::Cottage,
                WfcArchetype::Workshop,
                WfcArchetype::Guildhall,
                WfcArchetype::Townhouse,
            ],
        ),
        (
            "stilt",
            PaletteKind::Mangrove,
            [
                WfcArchetype::StiltHouse,
                WfcArchetype::FishMarket,
                WfcArchetype::Cottage,
                WfcArchetype::Workshop,
                WfcArchetype::Townhouse,
                WfcArchetype::StiltHouse,
            ],
        ),
    ];
    for (name, palette, arches) in themes {
        let mut frames = Vec::new();
        for (i, arch) in arches.iter().enumerate() {
            let seed = 17u64.wrapping_mul(i as u64 + 3);
            let (lot, volume) = stamp_wfc_lot(*arch, seed, palette);
            let title = format!("{} · {}", palette.label(), arch.label());
            frames.push(render_exterior(&volume, lot.rect, 3, &title));
        }
        let sheet = stitch_contact(&frames, 3, 8);
        save(&out_dir.join(format!("{stem}-{name}-contact.png")), &sheet)?;
    }
    Ok(())
}

fn write_round41_contact_sheet(out_dir: &std::path::Path, stem: &str) -> std::io::Result<()> {
    let specs = [
        (WfcArchetype::Cottage, PaletteKind::Oak, 11u64),
        (WfcArchetype::Cottage, PaletteKind::Spruce, 22),
        (WfcArchetype::Longhouse, PaletteKind::Oak, 33),
        (WfcArchetype::Longhouse, PaletteKind::Spruce, 44),
        (WfcArchetype::Townhouse, PaletteKind::Oak, 55),
        (WfcArchetype::Townhouse, PaletteKind::Sandstone, 66),
        (WfcArchetype::Workshop, PaletteKind::Oak, 77),
        (WfcArchetype::Workshop, PaletteKind::Spruce, 88),
        (WfcArchetype::Guildhall, PaletteKind::Oak, 99),
        (WfcArchetype::Guildhall, PaletteKind::Spruce, 111),
        (WfcArchetype::Townhouse, PaletteKind::Oak, 222),
        (WfcArchetype::Cottage, PaletteKind::Sandstone, 333),
    ];
    let mut frames = Vec::new();
    for &(arch, palette, seed) in &specs {
        let (lot, volume) = stamp_wfc_lot(arch, seed, palette);
        let title = format!("{} · seed {seed}", arch.label());
        frames.push(render_exterior(&volume, lot.rect, 3, &title));
    }
    let sheet = stitch_contact(&frames, 4, 8);
    save(&out_dir.join(format!("{stem}-contact.png")), &sheet)
}

fn stitch_contact(frames: &[RgbImage], cols: u32, pad: u32) -> RgbImage {
    let cols = cols.max(1);
    let rows = (frames.len() as u32).div_ceil(cols);
    let cw = frames.iter().map(RgbImage::width).max().unwrap_or(16);
    let ch = frames.iter().map(RgbImage::height).max().unwrap_or(16);
    let mut out = RgbImage::from_pixel(
        cols * (cw + pad) + pad,
        rows * (ch + pad) + pad,
        Rgb([168, 198, 230]),
    );
    for (i, frame) in frames.iter().enumerate() {
        let col = i as u32 % cols;
        let row = i as u32 / cols;
        let ox = pad + col * (cw + pad);
        let oy = pad + row * (ch + pad);
        for (px, py, pixel) in frame.enumerate_pixels() {
            if ox + px < out.width() && oy + py < out.height() {
                out.put_pixel(ox + px, oy + py, *pixel);
            }
        }
    }
    out
}

fn war_camp_track_eye(
    plan: &TownPlan,
    bounds: Rect,
    gate: (i32, i32),
    back: i32,
) -> (i32, i32, (f64, f64, f64)) {
    let blob = crate::stamp::blob_of(plan, gate.0, gate.1, CellKind::PalisadeGate);
    let (cx, cz) = bounds.center();
    let (dx, dz) = if blob.width() >= blob.depth() {
        (0, (gate.1 - cz).signum())
    } else {
        ((gate.0 - cx).signum(), 0)
    };
    let (dx, dz) = if dx == 0 && dz == 0 { (0, 1) } else { (dx, dz) };
    let mut track = (gate.0 + dx, gate.1 + dz);
    for step in 1..=back.max(1) {
        let x = gate.0 + dx * step;
        let z = gate.1 + dz * step;
        if plan.occ.kind(x, z).is_road_surface()
            || matches!(plan.occ.kind(x, z), CellKind::Green | CellKind::Empty)
        {
            track = (x, z);
        }
    }
    (track.0, track.1, (-f64::from(dx), -0.08, -f64::from(dz)))
}

fn largest_blob_in(plan: &TownPlan, bounds: Rect, kind: CellKind) -> Option<Rect> {
    let mut best: Option<Rect> = None;
    let mut best_n = 0;
    for z in bounds.min_z..=bounds.max_z {
        for x in bounds.min_x..=bounds.max_x {
            if plan.occ.kind(x, z) != kind {
                continue;
            }
            if best.is_some_and(|rect| rect.contains(x, z)) {
                continue;
            }
            let blob = crate::stamp::blob_of(plan, x, z, kind);
            let n = blob.width() * blob.depth();
            if n > best_n {
                best_n = n;
                best = Some(blob);
            }
        }
    }
    best
}

/// Complete house lots along a capital street, padded only for eaves so a
/// neighbour is not sliced into a floating wall.
fn town_street_cluster(plan: &TownPlan) -> Option<(Rect, Vec<u16>)> {
    let civilian = |lot: &Lot| {
        matches!(
            lot.kind,
            BuildingKind::Townhouse
                | BuildingKind::Timber
                | BuildingKind::Cottage
                | BuildingKind::Tavern
        ) && !plan
            .scenes
            .iter()
            .any(|scene| scene.kind == SceneKind::CathedralCity && scene.rect.intersects(lot.rect))
    };
    let mut best: Option<(i32, Rect, Vec<u16>)> = None;
    for seed in plan.lots.iter().filter(|lot| civilian(lot)) {
        let mut cluster = seed.rect;
        let mut ids = vec![seed.id];
        for other in plan.lots.iter().filter(|lot| civilian(lot)) {
            if other.id == seed.id || !other.rect.inflate(6).intersects(cluster) {
                continue;
            }
            let next = Rect::new(
                cluster.min_x.min(other.rect.min_x),
                cluster.min_z.min(other.rect.min_z),
                cluster.max_x.max(other.rect.max_x),
                cluster.max_z.max(other.rect.max_z),
            );
            if next.width() > 36 || next.depth() > 36 {
                continue;
            }
            cluster = next;
            ids.push(other.id);
        }
        let n = ids.len() as i32;
        match best {
            Some((best_n, _, _)) if n <= best_n => {}
            _ => best = Some((n, cluster, ids)),
        }
    }
    best.map(|(_, rect, ids)| (rect.inflate(1), ids))
}

fn town_street_keep(plan: &TownPlan, ids: &[u16], rect: Rect, x: i32, z: i32) -> bool {
    if !rect.contains(x, z) {
        return false;
    }
    let lot = plan.occ.lot(x, z);
    if ids.contains(&lot) {
        return true;
    }
    if plan.occ.kind(x, z) == CellKind::Eave {
        return crate::stamp::nearest_eave_lot(plan, x, z)
            .is_some_and(|owner| ids.contains(&owner.id));
    }
    plan.occ.kind(x, z).is_road_surface()
        || matches!(
            plan.occ.kind(x, z),
            CellKind::Green | CellKind::Plaza | CellKind::Well | CellKind::Fountain
        )
}

/// Tight high-tile iso around a road column, as a joining player would see.
pub fn write_eye_level_road(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
    x: i32,
    z: i32,
    title: &str,
) -> std::io::Result<()> {
    let ground = if plan.palette.is_stilt() {
        plan.heights.sea_level
    } else {
        plan.heights.height(x, z)
    };
    let rect = crate::geom::Rect::new(x - 14, z - 14, x + 14, z + 14);
    save(
        &out_dir.join(format!("{stem}.png")),
        &render_iso_view(
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            12,
            1,
            |_, y, _| y >= ground - 1 && y <= ground + 18,
            Some(title),
            false,
            0,
        ),
    )?;
    save(
        &out_dir.join(format!("{stem}-sw.png")),
        &render_iso_view(
            volume,
            rect.min_x,
            rect.min_z,
            rect.max_x,
            rect.max_z,
            12,
            1,
            |_, y, _| y >= ground - 1 && y <= ground + 18,
            Some(title),
            false,
            1,
        ),
    )?;
    Ok(())
}

/// Iso of one wall section: intact, after a blast crater, then restored.
pub fn write_breach_sequence(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<(i32, i32)> {
    std::fs::create_dir_all(out_dir)?;
    let keep = plan.castle.inner;
    let flag = plan.castle.flag;
    let wall = (plan.town.min_x..=plan.town.max_x)
        .flat_map(|x| (plan.town.min_z..=plan.town.max_z).map(move |z| (x, z)))
        .find(|&(x, z)| {
            matches!(
                plan.occ.kind(x, z),
                CellKind::TownWall | CellKind::CastleWall
            ) && ((x - keep.min_x).abs() > 8 || (z - keep.min_z).abs() > 8)
                && ((x - flag.0).abs() > 6 || (z - flag.1).abs() > 6)
        })
        .or_else(|| {
            (plan.town.min_x..=plan.town.max_x)
                .flat_map(|x| (plan.town.min_z..=plan.town.max_z).map(move |z| (x, z)))
                .find(|&(x, z)| {
                    matches!(
                        plan.occ.kind(x, z),
                        CellKind::TownWall | CellKind::CastleWall
                    )
                })
        })
        .ok_or_else(|| std::io::Error::other("no wall column to render"))?;
    let (wx, wz) = wall;
    let pad = 10;
    let before = render_iso(volume, wx - pad, wz - pad, wx + pad, wz + pad, 10, 1);
    save(&out_dir.join(format!("{stem}-before.png")), &before)?;
    let mut crater = clone_volume(volume);
    let air = Block::AIR.default_state;
    for dz in -3..=3 {
        for dx in -3..=3 {
            if dx * dx + dz * dz > 9 {
                continue;
            }
            let x = wx + dx;
            let z = wz + dz;
            let Some((top, _)) = crater.top(x, z) else {
                continue;
            };
            for y in (top - 6)..=top {
                crater.put(x, y, z, air);
            }
        }
    }
    let after = render_iso(&crater, wx - pad, wz - pad, wx + pad, wz + pad, 10, 1);
    save(&out_dir.join(format!("{stem}-after.png")), &after)?;
    let repaired = render_iso(volume, wx - pad, wz - pad, wx + pad, wz + pad, 10, 1);
    save(&out_dir.join(format!("{stem}-repaired.png")), &repaired)?;
    Ok(wall)
}

/// Iso of one gatehouse: intact, after a ram break, then restored from the plan.
pub fn write_gate_sequence(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<(i32, i32)> {
    std::fs::create_dir_all(out_dir)?;
    let keep = plan.castle.inner;
    let flag = plan.castle.flag;
    let gate = plan
        .gates
        .iter()
        .find(|g| {
            ((g.x - keep.min_x).abs() > 8 || (g.z - keep.min_z).abs() > 8)
                && ((g.x - flag.0).abs() > 6 || (g.z - flag.1).abs() > 6)
        })
        .or_else(|| plan.gates.first())
        .ok_or_else(|| std::io::Error::other("no gate to render"))?;
    let (gx, gz) = (gate.x, gate.z);
    let pad = 12;
    let before = render_iso(volume, gx - pad, gz - pad, gx + pad, gz + pad, 10, 1);
    save(&out_dir.join(format!("{stem}-before.png")), &before)?;
    let mut broken = clone_volume(volume);
    let air = Block::AIR.default_state;
    let fx = gate.facing.dx();
    let fz = gate.facing.dz();
    let wx = i32::from(fx == 0);
    let wz = i32::from(fz == 0);
    let gate_top = broken.top(gx, gz).map_or(80, |(y, _)| y);
    // Ram smash: strip the crown (visible in iso) and open a standing-height
    // tunnel through the leaves and flanking towers.
    for d in -4..=4 {
        for w in -5..=5 {
            let x = gx + fx * d + wx * w;
            let z = gz + fz * d + wz * w;
            let Some((top, _)) = broken.top(x, z) else {
                continue;
            };
            let floor = gate_top.saturating_sub(12).max(top.saturating_sub(14));
            for y in floor..=top {
                broken.put(x, y, z, air);
            }
        }
    }
    let after = render_iso(&broken, gx - pad, gz - pad, gx + pad, gz + pad, 10, 1);
    save(&out_dir.join(format!("{stem}-after.png")), &after)?;
    save(&out_dir.join(format!("{stem}-broken.png")), &after)?;
    let repaired = render_iso(volume, gx - pad, gz - pad, gx + pad, gz + pad, 10, 1);
    save(&out_dir.join(format!("{stem}-repaired.png")), &repaired)?;
    Ok((gx, gz))
}

fn write_flag_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    let (fx, fz) = plan.castle.flag;
    let castle = &plan.castle;
    let plinth_col = |x: i32, z: i32| {
        (x - fx).abs() <= 2
            && (z - fz).abs() <= 2
            && castle.keep_mass_at(x, z).is_none()
            && !castle.hall.contains(x, z)
            && !castle.chapel.contains(x, z)
            && !castle.kitchen.contains(x, z)
    };
    let mast_col = |x: i32, z: i32| plinth_col(x, z) && (x - fx).abs() <= 1 && (z - fz).abs() <= 1;
    let mut owned = clone_volume(volume);
    paint_flag_cloth(&mut owned, fx, fz, None);
    let crop = render_iso_view(
        &owned,
        fx - 4,
        fz - 4,
        fx + 4,
        fz + 4,
        28,
        1,
        |x, _, z| mast_col(x, z),
        Some("Flag plinth"),
        false,
        0,
    );
    save(&out_dir.join(format!("{stem}-flag-se.png")), &crop)?;
    let (kx, kz) = castle.keep.center();
    let mast_top = owned.top(fx, fz).map_or(80, |(y, _)| y);
    let court_floor = mast_top - FLAG_MAST_FENCES - 1;
    let mut rot = 0u8;
    let mut best = i32::MIN;
    for candidate in 0u8..4 {
        let (lx, lz) = iso_local(
            candidate,
            fx,
            fz,
            kx.min(fx),
            kz.min(fz),
            kx.max(fx),
            kz.max(fz),
        );
        let score = lx + lz;
        if score > best {
            best = score;
            rot = candidate;
        }
    }
    let court = render_iso_view(
        &owned,
        fx.min(kx) - 6,
        fz.min(kz) - 6,
        fx.max(kx) + 6,
        fz.max(kz) + 6,
        20,
        1,
        |x, y, z| {
            if castle.keep_mass_at(x, z).is_some() || castle.hall.contains(x, z) {
                y <= mast_top
            } else if plinth_col(x, z) {
                true
            } else {
                matches!(
                    plan.occ.kind(x, z),
                    CellKind::CastleCourt | CellKind::Plaza | CellKind::FlagPlinth
                ) && y <= court_floor + 1
            }
        },
        Some("Flag, keep behind"),
        false,
        rot,
    );
    save(&out_dir.join(format!("{stem}-flag-court-se.png")), &court)?;
    let mut flipped = clone_volume(volume);
    paint_flag_cloth(&mut flipped, fx, fz, Some(Block::BLACK_WOOL.default_state));
    let after = render_iso_view(
        &flipped,
        fx - 4,
        fz - 4,
        fx + 4,
        fz + 4,
        28,
        1,
        |x, _, z| mast_col(x, z),
        Some("Flag after capture"),
        false,
        0,
    );
    save(&out_dir.join(format!("{stem}-flag-se-flipped.png")), &after)?;
    Ok(())
}

fn clone_volume(volume: &VolumeSink) -> VolumeSink {
    VolumeSink {
        min_x: volume.min_x,
        min_y: volume.min_y,
        min_z: volume.min_z,
        sx: volume.sx,
        sy: volume.sy,
        sz: volume.sz,
        voxels: volume.voxels.clone(),
    }
}

fn paint_flag_cloth(volume: &mut VolumeSink, fx: i32, fz: i32, cloth: Option<&BlockState>) {
    let mut painted_banner = false;
    for y in volume.min_y..volume.min_y + volume.sy {
        let Some(state) = volume.get(fx, y, fz) else {
            continue;
        };
        let id = Block::from_state_id(state.id).id;
        let mapped = if id == Block::GREEN_BANNER.id {
            Block::GREEN_WOOL.default_state
        } else if id == Block::BLUE_BANNER.id {
            Block::BLUE_WOOL.default_state
        } else if id == Block::BLACK_BANNER.id {
            Block::BLACK_WOOL.default_state
        } else {
            continue;
        };
        volume.put(fx, y, fz, cloth.unwrap_or(mapped));
        painted_banner = true;
        break;
    }
    if !painted_banner && let Some((top, _)) = volume.top(fx, fz) {
        volume.put(
            fx,
            top + 1,
            fz,
            cloth.unwrap_or(Block::GREEN_WOOL.default_state),
        );
    }
    let Some(recolor) = cloth else {
        return;
    };
    for dz in -2..=2 {
        for dx in -2..=2 {
            if dx == 0 && dz == 0 {
                continue;
            }
            for y in volume.min_y..volume.min_y + volume.sy {
                let Some(state) = volume.get(fx + dx, y, fz + dz) else {
                    continue;
                };
                let id = Block::from_state_id(state.id).id;
                if id == Block::GREEN_WOOL.id
                    || id == Block::BLUE_WOOL.id
                    || id == Block::BLACK_WOOL.id
                    || id == Block::GREEN_BANNER.id
                    || id == Block::BLUE_BANNER.id
                    || id == Block::BLACK_BANNER.id
                {
                    volume.put(fx + dx, y, fz + dz, recolor);
                }
            }
        }
    }
}

fn write_scene_renders(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    let overview = overview_bounds(plan);
    let span = (overview.width() + overview.depth()).max(1);
    let tile = (1600 / span).clamp(2, 6);
    save(
        &out_dir.join(format!("{stem}-aerial.png")),
        &render_iso_view(
            volume,
            overview.min_x,
            overview.min_z,
            overview.max_x,
            overview.max_z,
            tile,
            1,
            |_, _, _| true,
            Some("Castle town · farms, roads, hinterland"),
            false,
            0,
        ),
    )?;
    let mega = megacity_bounds(plan);
    let mega_span = (mega.width() + mega.depth()).max(1);
    let mega_tile = (1800 / mega_span).clamp(2, 5);
    for (rot, name) in [(0u8, "se"), (1u8, "sw"), (2u8, "nw")] {
        save(
            &out_dir.join(format!("{stem}-showcase-{name}.png")),
            &render_iso_view(
                volume,
                mega.min_x,
                mega.min_z,
                mega.max_x,
                mega.max_z,
                mega_tile,
                1,
                |_, _, _| true,
                Some("Megacity · castle, cathedral, market, harbour, mills"),
                false,
                rot,
            ),
        )?;
    }

    let mut seen = Vec::new();
    for scene in &plan.scenes {
        if seen.contains(&scene.kind) {
            continue;
        }
        seen.push(scene.kind);
        let pad = match scene.kind {
            SceneKind::Harbour | SceneKind::Riverside => 4,
            SceneKind::PillagerCamp
            | SceneKind::PillagerStronghold
            | SceneKind::RuinedCastle
            | SceneKind::Farmstead
            | SceneKind::Hamlet
            | SceneKind::Cathedral
            | SceneKind::MountainFortress
            | SceneKind::Monastery
            | SceneKind::Mine
            | SceneKind::Ruin
            | SceneKind::Tourney
            | SceneKind::Frontier
            | SceneKind::Manor
            | SceneKind::Vineyard
            | SceneKind::Gorge
            | SceneKind::StaveChurch
            | SceneKind::Caravanserai
            | SceneKind::MarketQuarter
            | SceneKind::CraftsmenRow
            | SceneKind::NobleQuarter
            | SceneKind::DocksQuarter
            | SceneKind::LumberCamp
            | SceneKind::CathedralClose
            | SceneKind::Extramural
            | SceneKind::RuinedAbbey
            | SceneKind::CastleRuin
            | SceneKind::BanditHideout
            | SceneKind::BanditWarCamp
            | SceneKind::HermitTower
            | SceneKind::StoneCircle
            | SceneKind::Gallows
            | SceneKind::TollBridge
            | SceneKind::CharcoalCamp
            | SceneKind::RoadsideInn
            | SceneKind::WalledMarket
            | SceneKind::MillHamlet
            | SceneKind::Beacon
            | SceneKind::Watchtower
            | SceneKind::Quarry
            | SceneKind::SiegeCamp
            | SceneKind::HuntingLodge
            | SceneKind::Shipyard
            | SceneKind::Festival
            | SceneKind::RidgeMill
            | SceneKind::PilgrimChapel
            | SceneKind::CathedralCity => 6,
            _ => 3,
        };
        let mut rect = scene.rect;
        if scene.kind == SceneKind::Harbour {
            rect = harbour_scene_rect(plan, rect);
        } else if scene.kind == SceneKind::Cathedral {
            rect = cathedral_focus_rect(plan, rect);
        } else if scene.kind == SceneKind::StaveChurch {
            if let Some(lot) = plan.lots.iter().find(|lot| {
                lot.kind == BuildingKind::StaveChurch && scene.rect.intersects(lot.rect)
            }) {
                rect = lot.rect.inflate(6);
            }
        } else if scene.kind == SceneKind::Vineyard {
            // Keep the outer terraces in frame.
        } else if scene.kind == SceneKind::MillHamlet {
            rect = mill_hamlet_focus_rect(plan, rect);
        } else if scene.kind == SceneKind::Tourney {
            rect = tourney_focus_rect(plan, rect);
        } else if scene.kind == SceneKind::Quarry {
            rect = quarry_focus_rect(plan, rect);
        } else if scene.kind == SceneKind::TollBridge {
            rect = toll_focus_rect(plan, scene.rect);
        } else if scene.kind == SceneKind::WalledMarket {
            rect = scene.rect.inflate(2);
        } else if rect.width() > 56 || rect.depth() > 56 {
            let (cx, cz) = rect.center();
            rect = Rect::new(cx - 28, cz - 28, cx + 27, cz + 27);
        }
        let name = scene.kind.label().to_ascii_lowercase().replace(' ', "-");
        save(
            &out_dir.join(format!("{stem}-scene-{name}.png")),
            &render_exterior(volume, rect, pad, scene.kind.label()),
        )?;
    }
    if let Some(light) = largest_blob(plan, CellKind::Lighthouse) {
        save(
            &out_dir.join(format!("{stem}-scene-lighthouse.png")),
            &render_exterior(volume, light.inflate(8), 3, "Lighthouse · breakwater tip"),
        )?;
    }
    if let Some(mill) = plan
        .lots
        .iter()
        .find(|lot| lot.kind == BuildingKind::Windmill)
    {
        save(
            &out_dir.join(format!("{stem}-scene-windmill.png")),
            &render_exterior(
                volume,
                mill.rect.inflate(16),
                2,
                "Windmill · open-air sails",
            ),
        )?;
    }
    if let Some(mill) = plan
        .lots
        .iter()
        .find(|lot| lot.kind == BuildingKind::Watermill)
    {
        let mut rect = mill.rect.inflate(4);
        if let Some(wheel) = wheel_for_mill(plan, mill.rect) {
            rect = union_rect(rect, wheel.inflate(1));
            save(
                &out_dir.join(format!("{stem}-scene-water-wheel.png")),
                &render_wheel_elevation(volume, wheel, "Water wheel"),
            )?;
        }
        let river_rot = plan
            .lots
            .iter()
            .filter(|lot| lot.kind == BuildingKind::Watermill)
            .map(|lot| mill_river_rot(plan, lot.rect, lot.facing))
            .find(|&rot| rot == 0)
            .unwrap_or(2);
        save(
            &out_dir.join(format!("{stem}-scene-watermill.png")),
            &render_exterior_rot(
                volume,
                rect,
                1,
                "Watermill · wheel from the river",
                river_rot,
            ),
        )?;
        for (rot, name) in [(0u8, "se"), (1u8, "sw"), (2u8, "nw"), (3u8, "ne")] {
            save(
                &out_dir.join(format!("{stem}-scene-watermill-{name}.png")),
                &render_exterior_rot(volume, rect, 1, &format!("Watermill · {name}"), rot),
            )?;
        }
    }
    save(
        &out_dir.join(format!("{stem}-scene-market.png")),
        &render_exterior(volume, plan.market.inflate(16), 3, "Market square"),
    )?;
    if plan.capital {
        save(
            &out_dir.join(format!("{stem}-scene-capital.png")),
            &render_exterior(
                volume,
                plan.castle.bounds.inflate(6),
                4,
                "Royal capital · inner and outer bailey",
            ),
        )?;
    }
    if plan.walled_city {
        if let Some(walk) = wall_walk_rect(plan) {
            save(
                &out_dir.join(format!("{stem}-scene-wall-walk.png")),
                &render_exterior(volume, walk, 2, "City wall-walk · crenellated curtain"),
            )?;
            save(
                &out_dir.join(format!("{stem}-scene-curtain-ring.png")),
                &render_exterior(
                    volume,
                    walk.inflate(10),
                    2,
                    "City curtain · pomerium, wall and fosse",
                ),
            )?;
        }
        if let Some(cat) = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::Cathedral)
        {
            save(
                &out_dir.join(format!("{stem}-scene-cathedral-city.png")),
                &render_exterior(
                    volume,
                    cathedral_focus_rect(plan, cat.rect),
                    3,
                    match plan.palette {
                        PaletteKind::Sandstone => {
                            "Cathedral · sandstone basilica, minaret and gold dome"
                        }
                        PaletteKind::Spruce => "Cathedral · Romanesque spruce and stone",
                        PaletteKind::Oak => "Cathedral · gothic towers and spires",
                        PaletteKind::Mangrove => "Cathedral · timber nave on stilts",
                    },
                ),
            )?;
        }
        if let Some(sub) = plan
            .scenes
            .iter()
            .find(|scene| scene.kind == SceneKind::Extramural)
        {
            save(
                &out_dir.join(format!("{stem}-scene-extramural.png")),
                &render_exterior(
                    volume,
                    sub.rect.inflate(4),
                    2,
                    "Extramural suburb · cottages, tannery, almshouse",
                ),
            )?;
        }
    }
    if let Some(hull) = largest_blob(plan, CellKind::Ship) {
        save(
            &out_dir.join(format!("{stem}-scene-harbour-ship.png")),
            &render_exterior(volume, hull.inflate(6), 2, "Harbour · cog at the quay"),
        )?;
        save(
            &out_dir.join(format!("{stem}-scene-harbour-ship-close.png")),
            &render_exterior_rot(
                volume,
                hull.inflate(4),
                2,
                "Cog · pointed bow, crow's nest, billowed sail, yard",
                ship_beam_rot(hull),
            ),
        )?;
    }
    for kind in [
        SceneKind::RuinedAbbey,
        SceneKind::CastleRuin,
        SceneKind::BanditHideout,
        SceneKind::BanditWarCamp,
        SceneKind::HermitTower,
        SceneKind::StoneCircle,
        SceneKind::TollBridge,
        SceneKind::CharcoalCamp,
        SceneKind::RoadsideInn,
        SceneKind::WalledMarket,
        SceneKind::MillHamlet,
        SceneKind::Beacon,
        SceneKind::Watchtower,
        SceneKind::Harbour,
        SceneKind::Tourney,
        SceneKind::Monastery,
        SceneKind::Vineyard,
        SceneKind::Quarry,
        SceneKind::SiegeCamp,
        SceneKind::Riverside,
        SceneKind::Manor,
        SceneKind::HuntingLodge,
        SceneKind::Shipyard,
        SceneKind::Festival,
        SceneKind::RidgeMill,
        SceneKind::PilgrimChapel,
        SceneKind::PillagerStronghold,
        SceneKind::RuinedCastle,
        SceneKind::CathedralCity,
    ] {
        let scene = if kind == SceneKind::Watchtower {
            plan.scenes
                .iter()
                .find(|scene| {
                    scene.kind == kind
                        && plan.lots.iter().any(|lot| {
                            lot.kind == BuildingKind::Cottage && scene.rect.intersects(lot.rect)
                        })
                })
                .or_else(|| plan.scenes.iter().find(|scene| scene.kind == kind))
        } else {
            plan.scenes.iter().find(|scene| scene.kind == kind)
        };
        let Some(scene) = scene else {
            continue;
        };
        let rect = if kind == SceneKind::Quarry {
            quarry_focus_rect(plan, scene.rect)
        } else if kind == SceneKind::Shipyard {
            shipyard_focus_rect(plan, scene.rect)
        } else if kind == SceneKind::Festival {
            festival_focus_rect(plan, scene.rect)
        } else if kind == SceneKind::RidgeMill {
            mill_focus_rect(plan, scene.rect)
        } else if kind == SceneKind::TollBridge {
            toll_focus_rect(plan, scene.rect)
        } else if kind == SceneKind::Harbour {
            harbour_scene_rect(plan, scene.rect)
        } else if kind == SceneKind::Watchtower {
            scene.rect.inflate(8)
        } else {
            scene.rect.inflate(2)
        };
        let name = kind.label().to_ascii_lowercase().replace(' ', "-");
        let title = match kind {
            SceneKind::RuinedAbbey => "Ruined abbey · Tintern nave, tracery, arcade, graves",
            SceneKind::CastleRuin => "Castle ruin · broken curtain and keep on a hill",
            SceneKind::BanditHideout => "Bandit hideout · spread camp, spit, wagon, lookouts",
            SceneKind::BanditWarCamp => {
                "Bandit war camp · palisade, tents, lookout platform, stolen cart"
            }
            SceneKind::HermitTower => "Hermit's tower · balcony, chimney, garden",
            SceneKind::StoneCircle => "Stone circle · menhirs and fallen lintel",
            SceneKind::TollBridge => "Toll bridge · stone arch, gatehouse and tollhouse",
            SceneKind::CharcoalCamp => "Charcoal camp · earth clamps, log piles and huts",
            SceneKind::RoadsideInn => {
                "Coaching inn · open cobble yard, well, cart, hitching rail and trough"
            }
            SceneKind::WalledMarket => "Walled market · guildhall, stalls, palisade, well",
            SceneKind::MillHamlet => "Mill hamlet · wheel, race, granary",
            SceneKind::Beacon => "Hilltop beacon · brazier and watch-fire",
            SceneKind::Watchtower => {
                "Watchtower · battered base, timber hoarding, roof, beacon and keeper's hut"
            }
            SceneKind::Harbour => {
                "Harbour town · shoreline quay, timber jib cranes, warehouses, fishing huts, boats and lighthouse"
            }
            SceneKind::Tourney => {
                "Jousting lists · long tilt, covered stands, royal box and peaked pavilions"
            }
            SceneKind::Monastery => {
                "Priory · cloister garth, chapter house, scriptorium, herb garden"
            }
            SceneKind::Vineyard => "Vineyard · terraced hillside rows and press house",
            SceneKind::Quarry => {
                "Quarry · stepped benches, spoil heaps, timber jib crane, lodge and hut"
            }
            SceneKind::PilgrimChapel => {
                "Pilgrim chapel · west bell-cote, nave, pews and walled graves"
            }
            SceneKind::SiegeCamp => {
                "Siege camp · trebuchets outside, tent rows, palisade, ditch and bank"
            }
            SceneKind::Riverside => "Riverside village · stone bridge, ford and fishing weirs",
            SceneKind::Manor => "Motte-and-bailey · raised keep, palisade bailey, hall and stables",
            SceneKind::HuntingLodge => {
                "Hunting lodge · deer park, kennels and stables in the forest"
            }
            SceneKind::Shipyard => {
                "Shipyard · sloping slip, half-framed cog, treadwheel crane, pier and sawpit"
            }
            SceneKind::Festival => "Festival square · maypole, market cross and pillory",
            SceneKind::RidgeMill => "Ridge mill · oak-stock sails fixed to the hub",
            SceneKind::PillagerStronghold => {
                "Pillager stronghold · tall war tower, tents, cages, forge, siege yard"
            }
            SceneKind::RuinedCastle => {
                "Ruined castle · keep, curtain towers, fallen drum, chapel and gatehouse"
            }
            SceneKind::CathedralCity => {
                "Cathedral city · walled streets, market, guild halls and cathedral"
            }
            _ => kind.label(),
        };
        save(
            &out_dir.join(format!("{stem}-scene-{name}-close.png")),
            &render_exterior_rot(volume, rect, 2, title, 0),
        )?;
        save(
            &out_dir.join(format!("{stem}-scene-{name}-close-sw.png")),
            &render_exterior_rot(volume, rect, 2, title, 1),
        )?;
        save(
            &out_dir.join(format!("{stem}-scene-{name}-close-ne.png")),
            &render_exterior_rot(volume, rect, 2, title, 3),
        )?;
        if kind == SceneKind::Shipyard {
            save(
                &out_dir.join(format!("{stem}-scene-{name}-close-se.png")),
                &render_exterior_rot(volume, rect, 2, title, 2),
            )?;
            save(
                &out_dir.join(format!("{stem}-scene-{name}-close-nw.png")),
                &render_exterior_rot(volume, rect, 2, title, 3),
            )?;
        }
        if matches!(
            kind,
            SceneKind::Quarry | SceneKind::Watchtower | SceneKind::Harbour
        ) {
            save(
                &out_dir.join(format!("{stem}-scene-{name}-topdown.png")),
                &render_topdown_rect(plan, volume, rect.inflate(4)),
            )?;
        }
        if kind == SceneKind::Watchtower
            && let Some(hut) = plan
                .lots
                .iter()
                .find(|lot| lot.kind == BuildingKind::Cottage && scene.rect.intersects(lot.rect))
        {
            let hut_rect = hut.rect.inflate(6);
            save(
                &out_dir.join(format!("{stem}-scene-keeper-hut-close.png")),
                &render_exterior_rot(
                    volume,
                    hut_rect,
                    2,
                    "Watchtower · keeper's hut at the inland peak",
                    0,
                ),
            )?;
            save(
                &out_dir.join(format!("{stem}-scene-keeper-hut-topdown.png")),
                &render_topdown_rect(plan, volume, hut_rect.inflate(2)),
            )?;
        }
    }
    if let Some(market) = fish_market_lot(plan) {
        save(
            &out_dir.join(format!("{stem}-scene-fish-market.png")),
            &render_exterior(
                volume,
                market.rect.inflate(10),
                3,
                "Harbour · fish market on the quay",
            ),
        )?;
    }
    Ok(())
}

fn wheel_for_mill(plan: &TownPlan, mill: Rect) -> Option<Rect> {
    let pad = mill.inflate(8);
    let mut found: Option<Rect> = None;
    for z in pad.min_z..=pad.max_z {
        for x in pad.min_x..=pad.max_x {
            if plan.occ.kind(x, z) != CellKind::WaterWheel {
                continue;
            }
            found = Some(found.map_or_else(
                || Rect::new(x, z, x, z),
                |rect| {
                    Rect::new(
                        rect.min_x.min(x),
                        rect.min_z.min(z),
                        rect.max_x.max(x),
                        rect.max_z.max(z),
                    )
                },
            ));
        }
    }
    found
}

fn largest_blob(plan: &TownPlan, kind: CellKind) -> Option<Rect> {
    let mut best: Option<Rect> = None;
    let mut best_n = 0;
    for z in plan.occ.bounds.min_z..=plan.occ.bounds.max_z {
        for x in plan.occ.bounds.min_x..=plan.occ.bounds.max_x {
            if plan.occ.kind(x, z) != kind {
                continue;
            }
            if best.is_some_and(|rect| rect.contains(x, z)) {
                continue;
            }
            let blob = blob_kind(plan, x, z, kind);
            let n = blob.width() * blob.depth();
            if n > best_n {
                best_n = n;
                best = Some(blob);
            }
        }
    }
    best
}

fn blob_kind(plan: &TownPlan, x: i32, z: i32, kind: CellKind) -> Rect {
    let mut min_x = x;
    let mut max_x = x;
    let mut min_z = z;
    let mut max_z = z;
    for dz in -8..=8 {
        for dx in -8..=8 {
            if plan.occ.kind(x + dx, z + dz) == kind {
                min_x = min_x.min(x + dx);
                max_x = max_x.max(x + dx);
                min_z = min_z.min(z + dz);
                max_z = max_z.max(z + dz);
            }
        }
    }
    Rect::new(min_x, min_z, max_x, max_z)
}

fn wall_walk_rect(plan: &TownPlan) -> Option<Rect> {
    let wall = plan.town.inflate(2);
    let (cx, _) = wall.center();
    let candidates = [
        Rect::new(cx - 12, wall.max_z - 8, cx + 12, wall.max_z + 4),
        Rect::new(cx - 12, wall.min_z - 4, cx + 12, wall.min_z + 8),
        Rect::new(
            wall.max_x - 8,
            wall.center().1 - 12,
            wall.max_x + 4,
            wall.center().1 + 12,
        ),
        Rect::new(
            wall.min_x - 4,
            wall.center().1 - 12,
            wall.min_x + 8,
            wall.center().1 + 12,
        ),
    ];
    candidates.into_iter().find(|rect| {
        (rect.min_z..=rect.max_z).any(|z| {
            (rect.min_x..=rect.max_x).any(|x| {
                matches!(
                    plan.occ.kind(x, z),
                    CellKind::TownWall | CellKind::TownTower | CellKind::TownGate
                )
            })
        })
    })
}

/// Crop used for aerials and Features-chunk rerenders.
#[must_use]
pub fn overview_bounds(plan: &TownPlan) -> Rect {
    let mut bounds = plan.castle.bounds.inflate(8);
    bounds = union_rect(bounds, plan.market.inflate(24));
    bounds = union_rect(bounds, plan.town.inflate(8));
    for scene in &plan.scenes {
        if scene.kind == SceneKind::Harbour {
            bounds = union_rect(bounds, scene.rect.inflate(8));
            for kind in [
                CellKind::Ship,
                CellKind::Boat,
                CellKind::Breakwater,
                CellKind::Lighthouse,
                CellKind::Quay,
                CellKind::Crane,
                CellKind::Dock,
                CellKind::Slipway,
                CellKind::Ropewalk,
                CellKind::Sawpit,
            ] {
                if let Some(blob) = largest_blob(plan, kind) {
                    bounds = union_rect(bounds, blob.inflate(10));
                }
            }
            continue;
        }
        bounds = union_rect(bounds, scene.rect.inflate(8));
    }
    for lot in &plan.lots {
        if lot.kind == BuildingKind::Windmill {
            bounds = union_rect(bounds, lot.rect.inflate(16));
        }
    }
    Rect::new(
        bounds.min_x.max(plan.bounds.min_x),
        bounds.min_z.max(plan.bounds.min_z),
        bounds.max_x.min(plan.bounds.max_x),
        bounds.max_z.min(plan.bounds.max_z),
    )
}

fn megacity_bounds(plan: &TownPlan) -> Rect {
    let mut bounds = overview_bounds(plan);
    for kind in [
        CellKind::Ship,
        CellKind::Boat,
        CellKind::Breakwater,
        CellKind::Lighthouse,
        CellKind::WaterWheel,
        CellKind::Quay,
        CellKind::MillRace,
        CellKind::Slipway,
        CellKind::Ropewalk,
        CellKind::Sawpit,
    ] {
        if let Some(blob) = largest_blob(plan, kind) {
            bounds = union_rect(bounds, blob.inflate(10));
        }
    }
    for lot in &plan.lots {
        if matches!(lot.kind, BuildingKind::Watermill | BuildingKind::Windmill) {
            bounds = union_rect(bounds, lot.rect.inflate(12));
        }
    }
    Rect::new(
        bounds.min_x.max(plan.bounds.min_x),
        bounds.min_z.max(plan.bounds.min_z),
        bounds.max_x.min(plan.bounds.max_x),
        bounds.max_z.min(plan.bounds.max_z),
    )
}

fn mill_river_rot(plan: &TownPlan, mill: Rect, facing: Dir) -> u8 {
    let water = wheel_for_mill(plan, mill).map_or_else(
        || facing.opposite(),
        |wheel| {
            let (wx, wz) = wheel.center();
            let (mx, mz) = mill.center();
            if (wx - mx).abs() >= (wz - mz).abs() {
                if wx >= mx { Dir::East } else { Dir::West }
            } else if wz >= mz {
                Dir::South
            } else {
                Dir::North
            }
        },
    );
    match water {
        Dir::East | Dir::South => 0,
        Dir::West | Dir::North => 2,
    }
}

fn ship_beam_rot(hull: Rect) -> u8 {
    u8::from(hull.width() < hull.depth())
}

fn iso_local(
    rot: u8,
    x: i32,
    z: i32,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
) -> (i32, i32) {
    match rot % 4 {
        0 => (x - min_x, z - min_z),
        1 => (z - min_z, max_x - x),
        2 => (max_x - x, max_z - z),
        _ => (max_z - z, x - min_x),
    }
}

fn union_rect(a: Rect, b: Rect) -> Rect {
    Rect::new(
        a.min_x.min(b.min_x),
        a.min_z.min(b.min_z),
        a.max_x.max(b.max_x),
        a.max_z.max(b.max_z),
    )
}

fn write_cutaways(
    plan: &TownPlan,
    volume: &VolumeSink,
    out_dir: &std::path::Path,
    stem: &str,
) -> std::io::Result<()> {
    let hall = plan.castle.hall;
    let hall_floor = ridge_floor(plan, hall);
    save(
        &out_dir.join(format!("{stem}-hall-cutaway.png")),
        &render_room(
            volume,
            hall,
            hall_floor,
            hall_floor + 8,
            "Great hall · tables, banners, chandeliers",
        ),
    )?;

    let chapel = plan.castle.chapel;
    let chapel_floor = ridge_floor(plan, chapel);
    save(
        &out_dir.join(format!("{stem}-chapel-cutaway.png")),
        &render_room(
            volume,
            chapel,
            chapel_floor,
            chapel_floor + 5,
            "Chapel · pews, altar, stained glass",
        ),
    )?;

    let kitchen = plan.castle.kitchen;
    let kitchen_floor = ridge_floor(plan, kitchen);
    save(
        &out_dir.join(format!("{stem}-kitchen-cutaway.png")),
        &render_room(
            volume,
            kitchen,
            kitchen_floor,
            kitchen_floor + 4,
            "Kitchen · furnaces, cauldron, stores",
        ),
    )?;

    let barracks = plan.castle.barracks;
    let barracks_floor = ridge_floor(plan, barracks);
    save(
        &out_dir.join(format!("{stem}-barracks-cutaway.png")),
        &render_room(
            volume,
            barracks,
            barracks_floor,
            barracks_floor + 5,
            "Barracks · bunks and weapon racks",
        ),
    )?;

    let house_lot = plan.lots.iter().find(|lot| {
        matches!(
            lot.kind,
            BuildingKind::Cottage
                | BuildingKind::Timber
                | BuildingKind::Townhouse
                | BuildingKind::Tavern
        )
    });
    if let Some(lot) = house_lot {
        let floor = lot_floor(plan, lot);
        let (cut_title, ext_title) = match plan.palette {
            PaletteKind::Sandstone => (
                "Desert house · furnished rooms, flat roof",
                "Desert house · sandstone, flat roof, dome",
            ),
            PaletteKind::Spruce => (
                "Town house · bed, table, hearth",
                "Town house · dark timber, steep snowy gable",
            ),
            PaletteKind::Oak => (
                "Town house · bed, table, hearth",
                "Town house · timber frame, closed gable",
            ),
            PaletteKind::Mangrove => (
                "Stilt house · bed, table, fish racks",
                "Stilt house · mangrove on posts",
            ),
        };
        save(
            &out_dir.join(format!("{stem}-house-cutaway.png")),
            &render_room(volume, lot.rect, floor, floor + 3, cut_title),
        )?;
        save(
            &out_dir.join(format!("{stem}-house.png")),
            &render_exterior(volume, lot.rect, 2, ext_title),
        )?;
    }

    let inn_lot = plan.lots.iter().find(|lot| {
        lot.kind == BuildingKind::Tavern
            && plan.scenes.iter().any(|scene| {
                scene.kind == SceneKind::RoadsideInn && scene.rect.intersects(lot.rect)
            })
    });
    if let Some(lot) = inn_lot {
        let floor = lot_floor(plan, lot);
        save(
            &out_dir.join(format!("{stem}-inn-cutaway.png")),
            &render_room(
                volume,
                lot.rect,
                floor,
                floor + 8,
                "Inn · bar, kegs, hearth, rooms",
            ),
        )?;
        save(
            &out_dir.join(format!("{stem}-inn.png")),
            &render_exterior(
                volume,
                lot.rect.inflate(4),
                2,
                "Inn · jetty, dormers, coaching yard",
            ),
        )?;
    }

    let guild_lot = plan.lots.iter().find(|lot| {
        lot.kind == BuildingKind::TownHall
            && plan.scenes.iter().any(|scene| {
                scene.kind == SceneKind::WalledMarket && scene.rect.intersects(lot.rect)
            })
    });
    if let Some(lot) = guild_lot {
        let floor = lot_floor(plan, lot);
        save(
            &out_dir.join(format!("{stem}-guildhall-cutaway.png")),
            &render_room(
                volume,
                lot.rect,
                floor,
                floor + 8,
                "Guildhall · furnished hall in the walled market",
            ),
        )?;
    }

    let mill_lot = plan.lots.iter().find(|lot| {
        lot.kind == BuildingKind::Watermill
            && plan
                .scenes
                .iter()
                .any(|scene| scene.kind == SceneKind::MillHamlet && scene.rect.intersects(lot.rect))
    });
    if let Some(lot) = mill_lot {
        let floor = lot_floor(plan, lot);
        let mut view = lot.rect;
        if let Some(wheel) = wheel_for_mill(plan, lot.rect) {
            view = union_rect(view, wheel);
        }
        for z in lot.rect.min_z - 10..=lot.rect.max_z + 10 {
            for x in lot.rect.min_x - 10..=lot.rect.max_x + 10 {
                if matches!(plan.occ.kind(x, z), CellKind::MillRace | CellKind::Sluice) {
                    view = union_rect(view, Rect::new(x, z, x, z));
                }
            }
        }
        let (cx, cz) = lot.rect.center();
        let sea = plan.heights.sea_level;
        save(
            &out_dir.join(format!("{stem}-mill-hamlet-cutaway.png")),
            &render_iso_view(
                volume,
                view.min_x,
                view.min_z,
                view.max_x,
                view.max_z,
                0,
                1,
                |x, y, z| {
                    let cut = if matches!(lot.facing, Dir::East | Dir::West) {
                        z <= cz + 1
                    } else {
                        x <= cx + 1
                    };
                    cut && y >= sea - 6 && y <= floor + 10
                },
                Some("Mill hamlet · mill house, wheel and race"),
                true,
                0,
            ),
        )?;
    }

    let keep_mass = plan
        .castle
        .keep_masses
        .iter()
        .max_by_key(|mass| mass.spec.height)
        .copied();
    if let Some(mass) = keep_mass {
        let floor = ridge_floor(plan, mass.spec.bounds());
        let stories = (mass.spec.height / 4).max(1);
        let mut mid = None;
        for storey in 0..stories {
            let y0 = floor + storey * 4;
            let label = keep_storey_label(mass.spec.height, mass.spec.inner, storey);
            let title = format!("Keep · storey {storey} · {label}");
            let image = render_room(volume, mass.spec.bounds(), y0, y0 + 3, &title);
            save(
                &out_dir.join(format!("{stem}-keep-storey-{storey}.png")),
                &image,
            )?;
            if storey == stories / 2 {
                mid = Some(image);
            }
        }
        if let Some(image) = mid {
            save(&out_dir.join(format!("{stem}-keep-cutaway.png")), &image)?;
        }
        let gable_bounds = plan
            .castle
            .keep_masses
            .iter()
            .find(|m| matches!(m.spec.roof, RoofKind::Gable { .. }))
            .map_or(mass.spec.bounds(), |m| m.spec.bounds());
        save(
            &out_dir.join(format!("{stem}-keep.png")),
            &render_exterior(volume, gable_bounds.inflate(3), 3, "Keep · closed gables"),
        )?;
    } else {
        let keep = plan.castle.keep;
        let floor = ridge_floor(plan, keep);
        save(
            &out_dir.join(format!("{stem}-keep-cutaway.png")),
            &render_room(volume, keep, floor, floor + 5, "Keep · enclosed floors"),
        )?;
        save(
            &out_dir.join(format!("{stem}-keep.png")),
            &render_exterior(volume, keep.inflate(2), 3, "Keep · closed gables"),
        )?;
    }

    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::Cathedral)
    {
        let mut nave: Option<Rect> = None;
        for z in scene.rect.min_z..=scene.rect.max_z {
            for x in scene.rect.min_x..=scene.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::CathedralNave {
                    continue;
                }
                nave = Some(nave.map_or_else(
                    || Rect::new(x, z, x, z),
                    |rect| {
                        Rect::new(
                            rect.min_x.min(x),
                            rect.min_z.min(z),
                            rect.max_x.max(x),
                            rect.max_z.max(z),
                        )
                    },
                ));
            }
        }
        if let Some(nave) = nave {
            let floor = ridge_floor(plan, nave);
            save(
                &out_dir.join(format!("{stem}-cathedral-cutaway.png")),
                &render_room(
                    volume,
                    nave,
                    floor,
                    floor + 10,
                    "Cathedral · nave cutaway, pews, altar, chandeliers",
                ),
            )?;
            let cz = nave.center().1;
            save(
                &out_dir.join(format!("{stem}-scene-rose.png")),
                &render_exterior(
                    volume,
                    Rect::new(nave.min_x - 2, cz - 8, nave.min_x + 4, cz + 8),
                    3,
                    "Cathedral · rose window",
                ),
            )?;
            save(
                &out_dir.join(format!("{stem}-scene-rose-west.png")),
                &render_elevation_west(
                    volume,
                    nave.min_x,
                    nave.min_z - 6,
                    nave.max_z + 6,
                    floor,
                    floor + 36,
                    floor + 21,
                    "West front",
                ),
            )?;
        }
    }

    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::PillagerStronghold)
    {
        if let Some(lot) = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Watchtower && scene.rect.intersects(lot.rect))
        {
            let floor = lot_floor(plan, lot);
            save(
                &out_dir.join(format!("{stem}-stronghold-tower-cutaway.png")),
                &render_room(
                    volume,
                    lot.rect,
                    floor,
                    floor + crate::scenes::WAR_TOWER_H + 2,
                    "Stronghold · war tower interior",
                ),
            )?;
        }
        if let Some(lot) = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Blacksmith && scene.rect.intersects(lot.rect))
        {
            let floor = lot_floor(plan, lot);
            save(
                &out_dir.join(format!("{stem}-stronghold-forge-cutaway.png")),
                &render_room(
                    volume,
                    lot.rect,
                    floor,
                    floor + 7,
                    "Stronghold · forge and armoury",
                ),
            )?;
        }
        let mut cage: Option<Rect> = None;
        for z in scene.rect.min_z..=scene.rect.max_z {
            for x in scene.rect.min_x..=scene.rect.max_x {
                if plan.occ.kind(x, z) != CellKind::Cage {
                    continue;
                }
                cage = Some(cage.map_or_else(
                    || Rect::new(x, z, x, z),
                    |rect| {
                        Rect::new(
                            rect.min_x.min(x),
                            rect.min_z.min(z),
                            rect.max_x.max(x),
                            rect.max_z.max(z),
                        )
                    },
                ));
            }
        }
        if let Some(cage) = cage {
            let floor = ridge_floor(plan, cage);
            save(
                &out_dir.join(format!("{stem}-stronghold-dungeon-cutaway.png")),
                &render_room(
                    volume,
                    cage,
                    floor,
                    floor + 5,
                    "Stronghold · cage pen with captives",
                ),
            )?;
        }
    }

    if let Some(scene) = plan
        .scenes
        .iter()
        .find(|scene| scene.kind == SceneKind::RuinedCastle)
        && let Some(lot) = plan
            .lots
            .iter()
            .find(|lot| lot.kind == BuildingKind::Outpost && scene.rect.intersects(lot.rect))
    {
        let floor = ridge_floor(plan, lot.rect);
        save(
            &out_dir.join(format!("{stem}-ruined-keep-cutaway.png")),
            &render_room(
                volume,
                lot.rect,
                floor,
                floor + 16,
                "Ruined castle · half-intact keep",
            ),
        )?;
        save(
            &out_dir.join(format!("{stem}-ruined-crypt-cutaway.png")),
            &render_room(
                volume,
                lot.rect,
                floor - 5,
                floor - 1,
                "Ruined castle · furnished crypt",
            ),
        )?;
    }
    Ok(())
}

fn lot_floor(plan: &TownPlan, lot: &crate::buildings::Lot) -> i32 {
    if lot.kind == BuildingKind::Watermill {
        let (_, hi) = plan.heights.range(
            lot.rect.min_x,
            lot.rect.min_z,
            lot.rect.max_x,
            lot.rect.max_z,
        );
        return hi.max(plan.heights.sea_level + 2);
    }
    plan.heights
        .mean(
            lot.rect.min_x,
            lot.rect.min_z,
            lot.rect.max_x,
            lot.rect.max_z,
        )
        .max(plan.heights.sea_level + 2)
}

fn toll_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for z in fallback.min_z..=fallback.max_z {
        for x in fallback.min_x..=fallback.max_x {
            if matches!(
                plan.occ.kind(x, z),
                CellKind::Bridge | CellKind::PalisadeGate | CellKind::Palisade
            ) {
                grow(&mut rect, x, z);
            }
        }
    }
    for lot in &plan.lots {
        if lot.kind == BuildingKind::Watchtower && fallback.intersects(lot.rect) {
            grow(&mut rect, lot.rect.min_x, lot.rect.min_z);
            grow(&mut rect, lot.rect.max_x, lot.rect.max_z);
        }
        if lot.kind == BuildingKind::Cottage
            && fallback.contains(lot.rect.center().0, lot.rect.center().1)
        {
            grow(&mut rect, lot.rect.min_x, lot.rect.min_z);
            grow(&mut rect, lot.rect.max_x, lot.rect.max_z);
        }
    }
    rect.unwrap_or(fallback).inflate(2)
}

fn mill_hamlet_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let Some(mill) = plan
        .lots
        .iter()
        .find(|lot| lot.kind == BuildingKind::Watermill && fallback.intersects(lot.rect))
    else {
        return fallback;
    };
    let mut rect = mill.rect.inflate(6);
    if let Some(wheel) = wheel_for_mill(plan, mill.rect) {
        rect = union_rect(rect, wheel.inflate(2));
    }
    for lot in &plan.lots {
        if matches!(lot.kind, BuildingKind::Barn | BuildingKind::Cottage)
            && fallback.intersects(lot.rect)
        {
            rect = union_rect(rect, lot.rect.inflate(2));
        }
    }
    rect
}

fn tourney_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for z in fallback.min_z..=fallback.max_z {
        for x in fallback.min_x..=fallback.max_x {
            if matches!(
                plan.occ.kind(x, z),
                CellKind::TourneyList | CellKind::TourneyStand | CellKind::Tent | CellKind::WarTent
            ) {
                grow(&mut rect, x, z);
            }
        }
    }
    rect.unwrap_or(fallback).inflate(3)
}

fn quarry_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for z in fallback.min_z..=fallback.max_z {
        for x in fallback.min_x..=fallback.max_x {
            if matches!(
                plan.occ.kind(x, z),
                CellKind::CampCourt
                    | CellKind::Crane
                    | CellKind::CutStone
                    | CellKind::MineRail
                    | CellKind::MineSpoil
            ) {
                grow(&mut rect, x, z);
            }
        }
    }
    for lot in &plan.lots {
        if matches!(lot.kind, BuildingKind::Blacksmith | BuildingKind::Cottage)
            && fallback.intersects(lot.rect)
        {
            grow(&mut rect, lot.rect.min_x, lot.rect.min_z);
            grow(&mut rect, lot.rect.max_x, lot.rect.max_z);
        }
    }
    rect.unwrap_or(fallback).inflate(3)
}

fn shipyard_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for z in fallback.min_z..=fallback.max_z {
        for x in fallback.min_x..=fallback.max_x {
            if !plan.has_scene(x, z, SceneKind::Shipyard) {
                continue;
            }
            if matches!(
                plan.occ.kind(x, z),
                CellKind::Slipway
                    | CellKind::Ship
                    | CellKind::Crane
                    | CellKind::Ropewalk
                    | CellKind::CutStone
                    | CellKind::Sawpit
                    | CellKind::Dock
                    | CellKind::Boat
            ) {
                grow(&mut rect, x, z);
            }
        }
    }
    let core = rect.unwrap_or(fallback);
    for lot in &plan.lots {
        if matches!(lot.kind, BuildingKind::Blacksmith | BuildingKind::Cottage)
            && (lot.rect.intersects(core) || lot.rect.intersects(fallback))
            && plan.has_scene(
                (lot.rect.min_x + lot.rect.max_x) / 2,
                (lot.rect.min_z + lot.rect.max_z) / 2,
                SceneKind::Shipyard,
            )
        {
            grow(&mut rect, lot.rect.min_x, lot.rect.min_z);
            grow(&mut rect, lot.rect.max_x, lot.rect.max_z);
        }
    }
    rect.unwrap_or(fallback).inflate(3)
}

fn festival_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for z in fallback.min_z..=fallback.max_z {
        for x in fallback.min_x..=fallback.max_x {
            if matches!(
                plan.occ.kind(x, z),
                CellKind::Maypole
                    | CellKind::MarketCross
                    | CellKind::Pillory
                    | CellKind::Well
                    | CellKind::Fountain
            ) {
                grow(&mut rect, x, z);
            }
        }
    }
    complete_house_lots(plan, rect.unwrap_or(fallback).inflate(8))
}

fn complete_house_lots(plan: &TownPlan, rect: Rect) -> Rect {
    let mut out = rect;
    for lot in &plan.lots {
        if matches!(
            lot.kind,
            BuildingKind::Cathedral
                | BuildingKind::Monastery
                | BuildingKind::TownHall
                | BuildingKind::Church
                | BuildingKind::StaveChurch
        ) {
            continue;
        }
        if lot.rect.width() > 16 || lot.rect.depth() > 14 {
            continue;
        }
        if lot.rect.intersects(rect) {
            out = Rect::new(
                out.min_x.min(lot.rect.min_x),
                out.min_z.min(lot.rect.min_z),
                out.max_x.max(lot.rect.max_x),
                out.max_z.max(lot.rect.max_z),
            );
        }
    }
    out
}

fn lot_near_curtain(plan: &TownPlan, lot: &Lot) -> bool {
    for z in lot.rect.min_z.saturating_sub(2)..=lot.rect.max_z + 2 {
        for x in lot.rect.min_x.saturating_sub(2)..=lot.rect.max_x + 2 {
            if matches!(
                plan.occ.kind(x, z),
                CellKind::TownWall
                    | CellKind::TownTower
                    | CellKind::TownGate
                    | CellKind::Breakwater
            ) {
                return true;
            }
        }
    }
    false
}

fn mill_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let mut rect: Option<Rect> = None;
    let grow = |rect: &mut Option<Rect>, x: i32, z: i32| {
        *rect = Some(rect.map_or_else(
            || Rect::new(x, z, x, z),
            |r| {
                Rect::new(
                    r.min_x.min(x),
                    r.min_z.min(z),
                    r.max_x.max(x),
                    r.max_z.max(z),
                )
            },
        ));
    };
    for lot in &plan.lots {
        if lot.kind == BuildingKind::Windmill && fallback.intersects(lot.rect) {
            grow(&mut rect, lot.rect.min_x - 6, lot.rect.min_z - 6);
            grow(&mut rect, lot.rect.max_x + 6, lot.rect.max_z + 6);
        }
        if matches!(
            lot.kind,
            BuildingKind::Cottage | BuildingKind::Barn | BuildingKind::Timber | BuildingKind::Stall
        ) && lot.rect.intersects(fallback)
            && !lot_near_curtain(plan, lot)
        {
            grow(&mut rect, lot.rect.min_x, lot.rect.min_z);
            grow(&mut rect, lot.rect.max_x, lot.rect.max_z);
        }
    }
    rect.unwrap_or(fallback).inflate(4)
}

fn render_room(
    volume: &VolumeSink,
    rect: crate::geom::Rect,
    floor: i32,
    lid: i32,
    title: &str,
) -> RgbImage {
    let cx = rect.center().0;
    render_iso_view(
        volume,
        rect.min_x - 2,
        rect.min_z - 2,
        rect.max_x + 2,
        rect.max_z + 2,
        0,
        1,
        |x, y, _z| x <= cx + 1 && y >= floor - 1 && y <= lid,
        Some(title),
        true,
        0,
    )
}

fn cathedral_focus_rect(plan: &TownPlan, fallback: Rect) -> Rect {
    let Some(nave) = largest_blob(plan, CellKind::CathedralNave) else {
        return fallback;
    };
    let mut rect = nave.inflate(8);
    for kind in [
        CellKind::CathedralTower,
        CellKind::CathedralChoir,
        CellKind::CathedralTransept,
        CellKind::CathedralButtress,
    ] {
        if let Some(blob) = largest_blob(plan, kind) {
            rect = union_rect(rect, blob.inflate(4));
        }
    }
    rect
}

fn stall_touches(plan: &TownPlan, lot: &Lot, kinds: &[CellKind]) -> bool {
    (lot.rect.min_z.saturating_sub(6)..=lot.rect.max_z + 6).any(|z| {
        (lot.rect.min_x.saturating_sub(6)..=lot.rect.max_x + 6)
            .any(|x| kinds.contains(&plan.occ.kind(x, z)))
    })
}

fn fish_market_lot(plan: &TownPlan) -> Option<&Lot> {
    let fleet = [
        CellKind::Ship,
        CellKind::Boat,
        CellKind::Dock,
        CellKind::Crane,
    ];
    let quay = [CellKind::Quay, CellKind::Harbor];
    plan.lots
        .iter()
        .find(|lot| lot.kind == BuildingKind::Stall && stall_touches(plan, lot, &fleet))
        .or_else(|| {
            plan.lots
                .iter()
                .find(|lot| lot.kind == BuildingKind::Stall && stall_touches(plan, lot, &quay))
        })
}

fn harbour_scene_rect(plan: &TownPlan, scene: Rect) -> Rect {
    let hull = largest_blob(plan, CellKind::Ship);
    let crane = largest_blob(plan, CellKind::Crane);
    let dock = largest_blob(plan, CellKind::Dock);
    let shore = hull.or(crane).or(dock).unwrap_or(scene);
    let mut rect = shore.inflate(14);
    if let Some(h) = hull {
        rect = union_rect(rect, h.inflate(8));
    }
    let (sx, sz) = shore.center();
    if rect.width() > 72 {
        rect = Rect::new(sx - 36, rect.min_z, sx + 35, rect.max_z);
    }
    if rect.depth() > 72 {
        rect = Rect::new(rect.min_x, sz - 36, rect.max_x, sz + 35);
    }
    rect
}

fn render_wheel_elevation(volume: &VolumeSink, wheel: Rect, title: &str) -> RgbImage {
    let along_x = wheel.width() >= wheel.depth();
    let (along0, along1) = if along_x {
        (wheel.min_x, wheel.max_x)
    } else {
        (wheel.min_z, wheel.max_z)
    };
    let (cross0, cross1) = if along_x {
        (wheel.min_z, wheel.max_z)
    } else {
        (wheel.min_x, wheel.max_x)
    };
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for along in along0..=along1 {
        for cross in cross0..=cross1 {
            let (x, z) = if along_x {
                (along, cross)
            } else {
                (cross, along)
            };
            if let Some((top, _)) = volume.top(x, z) {
                max_y = max_y.max(top);
                min_y = min_y.min(top - 12);
            }
        }
    }
    if min_y > max_y {
        min_y = 0;
        max_y = 16;
    }
    let scale = 14u32;
    let span = (along1 - along0 + 3).max(1) as u32;
    let span_y = (max_y - min_y + 1).max(1) as u32;
    let label_h = 28u32;
    let width = (span * scale + 8).max(220);
    let height = span_y * scale + 8 + label_h;
    let mut image = ImageBuffer::from_pixel(width, height, Rgb([168u8, 198, 230]));
    for along in along0..=along1 {
        for y in min_y..=max_y {
            let mut chosen = None;
            for cross in cross0..=cross1 {
                let (x, z) = if along_x {
                    (along, cross)
                } else {
                    (cross, along)
                };
                let Some(state) = volume.get(x, y, z).filter(|s| !s.is_air()) else {
                    continue;
                };
                let id = Block::from_state_id(state.id).id;
                let wooden = id == Block::STRIPPED_OAK_LOG.id
                    || id == Block::OAK_LOG.id
                    || id == Block::OAK_PLANKS.id
                    || id == Block::OAK_FENCE.id;
                if wooden {
                    chosen = Some(state);
                    break;
                }
                if chosen.is_none() {
                    chosen = Some(state);
                }
            }
            let Some(state) = chosen else {
                continue;
            };
            let rgb = block_rgb(state);
            let px = ((along - along0 + 1) as u32) * scale + 4;
            let py = ((max_y - y) as u32) * scale + 4 + label_h;
            for sy in 0..scale {
                for sx in 0..scale {
                    image.put_pixel(px + sx, py + sy, Rgb(rgb));
                }
            }
        }
    }
    blit_label(&mut image, title);
    image
}

fn render_elevation_west(
    volume: &VolumeSink,
    wall_x: i32,
    min_z: i32,
    max_z: i32,
    min_y: i32,
    max_y: i32,
    rose_top: i32,
    title: &str,
) -> RgbImage {
    let scale = 14u32;
    let span_z = (max_z - min_z + 1).max(1) as u32;
    let span_y = (max_y - min_y + 1).max(1) as u32;
    let label_h = 28u32;
    let width = span_z * scale + 8;
    let height = span_y * scale + 8 + label_h;
    let mut image = ImageBuffer::from_pixel(width, height, Rgb([168u8, 198, 230]));
    for z in min_z..=max_z {
        for y in min_y..=max_y {
            let Some(state) = facade_state(volume, wall_x, y, z) else {
                continue;
            };
            let id = Block::from_state_id(state.id).id;
            if y <= rose_top
                && (id == Block::DEEPSLATE_TILES.id
                    || id == Block::DEEPSLATE_TILE_STAIRS.id
                    || id == Block::DEEPSLATE_TILE_SLAB.id)
            {
                continue;
            }
            let rgb = block_rgb(state);
            let px = ((z - min_z) as u32) * scale + 4;
            let py = ((max_y - y) as u32) * scale + 4 + label_h;
            for sy in 0..scale {
                for sx in 0..scale {
                    image.put_pixel(px + sx, py + sy, Rgb(rgb));
                }
            }
        }
    }
    blit_label(&mut image, title);
    image
}

fn facade_state(volume: &VolumeSink, wall_x: i32, y: i32, z: i32) -> Option<&BlockState> {
    for dx in -1..=4 {
        if let Some(state) = volume.get(wall_x + dx, y, z).filter(|s| !s.is_air()) {
            return Some(state);
        }
    }
    None
}

fn render_exterior(
    volume: &VolumeSink,
    rect: crate::geom::Rect,
    pad: i32,
    title: &str,
) -> RgbImage {
    render_exterior_rot(volume, rect, pad, title, 0)
}

fn render_exterior_rot(
    volume: &VolumeSink,
    rect: crate::geom::Rect,
    pad: i32,
    title: &str,
    rot: u8,
) -> RgbImage {
    render_iso_view(
        volume,
        rect.min_x - pad,
        rect.min_z - pad,
        rect.max_x + pad,
        rect.max_z + pad,
        0,
        1,
        |_, _, _| true,
        Some(title),
        false,
        rot,
    )
}

fn save(path: &std::path::Path, image: &RgbImage) -> std::io::Result<()> {
    image
        .save(path)
        .map_err(|e| std::io::Error::other(e.to_string()))
}

fn block_rgb(state: &BlockState) -> [u8; 3] {
    let block = Block::from_state_id(state.id);
    let id = block.id;
    // Hand-tuned colors for the blocks towns actually use. Mojang textures
    // are not redistributed here.
    if id == Block::GRASS_BLOCK.id {
        return [86, 158, 61];
    }
    if id == Block::DIRT_PATH.id {
        return [148, 118, 72];
    }
    if id == Block::COARSE_DIRT.id {
        return [110, 80, 55];
    }
    if id == Block::GRAVEL.id {
        return [132, 127, 126];
    }
    if id == Block::DIRT.id {
        return [134, 96, 67];
    }
    if id == Block::COBBLESTONE.id || id == Block::MOSSY_COBBLESTONE.id {
        return [127, 127, 127];
    }
    if id == Block::STONE_BRICKS.id || id == Block::CRACKED_STONE_BRICKS.id {
        return [122, 122, 122];
    }
    if id == Block::MOSSY_STONE_BRICKS.id {
        return [115, 121, 105];
    }
    if id == Block::ANDESITE.id {
        return [136, 136, 136];
    }
    if id == Block::TUFF.id {
        return [108, 109, 102];
    }
    if id == Block::DEEPSLATE_BRICKS.id || id == Block::DEEPSLATE.id {
        return [70, 70, 74];
    }
    if id == Block::DEEPSLATE_TILES.id
        || id == Block::DEEPSLATE_TILE_STAIRS.id
        || id == Block::DEEPSLATE_TILE_SLAB.id
        || id == Block::DEEPSLATE_TILE_WALL.id
    {
        return [48, 50, 54];
    }
    if id == Block::SMOOTH_STONE.id || id == Block::SMOOTH_STONE_SLAB.id {
        return [176, 176, 172];
    }
    if id == Block::PURPLE_STAINED_GLASS_PANE.id || id == Block::PURPLE_STAINED_GLASS.id {
        return [118, 46, 156];
    }
    if id == Block::BLUE_STAINED_GLASS_PANE.id || id == Block::BLUE_STAINED_GLASS.id {
        return [46, 78, 178];
    }
    if id == Block::RED_STAINED_GLASS.id {
        return [170, 40, 40];
    }
    if id == Block::YELLOW_STAINED_GLASS_PANE.id || id == Block::YELLOW_STAINED_GLASS.id {
        return [216, 178, 56];
    }
    if id == Block::VINE.id {
        return [46, 110, 40];
    }
    if id == Block::OAK_LOG.id || id == Block::STRIPPED_OAK_LOG.id {
        return [109, 85, 50];
    }
    if id == Block::SPRUCE_LOG.id {
        return [58, 37, 16];
    }
    if id == Block::OAK_PLANKS.id {
        return [162, 130, 78];
    }
    if id == Block::BIRCH_PLANKS.id {
        return [216, 204, 160];
    }
    if id == Block::WHITE_TERRACOTTA.id
        || id == Block::CALCITE.id
        || id == Block::LIGHT_GRAY_TERRACOTTA.id
    {
        return [220, 214, 200];
    }
    if id == Block::DARK_OAK_STAIRS.id
        || id == Block::DARK_OAK_SLAB.id
        || id == Block::DARK_OAK_LOG.id
        || id == Block::STRIPPED_DARK_OAK_LOG.id
        || id == Block::DARK_OAK_PLANKS.id
        || id == Block::DARK_OAK_FENCE.id
        || id == Block::DARK_OAK_FENCE_GATE.id
    {
        return [78, 52, 24];
    }
    if id == Block::DARK_OAK_LEAVES.id {
        return [36, 90, 28];
    }
    if id == Block::BROWN_WOOL.id {
        return [114, 71, 40];
    }
    if id == Block::PURPLE_WOOL.id {
        return [118, 46, 156];
    }
    if id == Block::IRON_CHAIN.id {
        return [70, 70, 78];
    }
    if id == Block::CAMPFIRE.id {
        return [220, 110, 32];
    }
    if id == Block::ANVIL.id {
        return [72, 72, 76];
    }
    if id == Block::SPRUCE_STAIRS.id
        || id == Block::SPRUCE_PLANKS.id
        || id == Block::SPRUCE_SLAB.id
        || id == Block::STRIPPED_SPRUCE_LOG.id
    {
        return [114, 84, 48];
    }
    if id == Block::STONE_BRICK_STAIRS.id || id == Block::STONE_BRICK_SLAB.id {
        return [122, 122, 122];
    }
    if id == Block::IRON_BARS.id {
        return [90, 90, 98];
    }
    if id == Block::LANTERN.id || id == Block::CANDLE.id {
        return [240, 190, 70];
    }
    if id == Block::BOOKSHELF.id {
        return [140, 90, 45];
    }
    if id == Block::RED_CARPET.id || id == Block::RED_WOOL.id || id == Block::RED_BED.id {
        return [160, 36, 36];
    }
    if id == Block::WHITE_BED.id {
        return [230, 230, 225];
    }
    if id == Block::OAK_DOOR.id || id == Block::SPRUCE_DOOR.id {
        return [110, 78, 40];
    }
    if id == Block::RED_STAINED_GLASS_PANE.id {
        return [170, 40, 40];
    }
    if id == Block::YELLOW_STAINED_GLASS_PANE.id {
        return [210, 190, 50];
    }
    if id == Block::FURNACE.id || id == Block::SMOKER.id || id == Block::BLAST_FURNACE.id {
        return [80, 80, 80];
    }
    if id == Block::BARREL.id || id == Block::CHEST.id {
        return [130, 88, 40];
    }
    if id == Block::RED_BANNER.id {
        return [160, 32, 32];
    }
    if id == Block::YELLOW_BANNER.id || id == Block::YELLOW_WOOL.id {
        return [230, 200, 40];
    }
    if id == Block::BLACK_BANNER.id || id == Block::BLACK_WOOL.id {
        return [28, 28, 32];
    }
    if id == Block::GRAY_WOOL.id {
        return [90, 90, 94];
    }
    if id == Block::OAK_FENCE.id || id == Block::SPRUCE_FENCE.id {
        return [120, 90, 50];
    }
    if id == Block::RED_WOOL.id || id == Block::RED_TERRACOTTA.id {
        return [160, 36, 36];
    }
    if id == Block::WHITE_WOOL.id {
        return [230, 230, 225];
    }
    if id == Block::GLOWSTONE.id {
        return [248, 210, 90];
    }
    if id == Block::SEA_LANTERN.id {
        return [172, 220, 214];
    }
    if id == Block::GLASS.id || id == Block::GLASS_PANE.id {
        return [190, 220, 230];
    }
    if id == Block::SWEET_BERRY_BUSH.id {
        return [62, 118, 40];
    }
    if id == Block::OAK_LEAVES.id || id == Block::SPRUCE_LEAVES.id || id == Block::JUNGLE_LEAVES.id
    {
        return [48, 116, 40];
    }
    if id == Block::JUNGLE_LOG.id {
        return [86, 62, 28];
    }
    if id == Block::WHITE_BANNER.id {
        return [236, 236, 230];
    }
    if id == Block::SNOW.id || id == Block::SNOW_BLOCK.id {
        return [240, 244, 248];
    }
    if id == Block::RAIL.id {
        return [90, 90, 90];
    }
    if id == Block::GRINDSTONE.id {
        return [130, 130, 128];
    }
    if id == Block::WATER.id {
        return [45, 82, 162];
    }
    if id == Block::GOLD_BLOCK.id {
        return [252, 210, 42];
    }
    if id == Block::YELLOW_TERRACOTTA.id {
        return [230, 168, 42];
    }
    if id == Block::ORANGE_TERRACOTTA.id {
        return [220, 118, 36];
    }
    if id == Block::ORANGE_STAINED_GLASS_PANE.id {
        return [220, 130, 40];
    }
    if id == Block::SAND.id || id == Block::SANDSTONE.id || id == Block::CUT_SANDSTONE.id {
        return [219, 207, 163];
    }
    if id == Block::FARMLAND.id {
        return [95, 58, 31];
    }
    if id == Block::WHEAT.id || id == Block::CARROTS.id || id == Block::POTATOES.id {
        return [180, 170, 55];
    }
    if id == Block::HAY_BLOCK.id {
        return [182, 154, 52];
    }
    if let Some(color) = MapColor::from_id(block.map_color) {
        let (r, g, b) = color.rgb;
        if r != 0 || g != 0 || b != 0 {
            return [r, g, b];
        }
    }
    [96, 96, 96]
}

fn shade(rgb: [u8; 3], light: f32) -> Rgb<u8> {
    let f = light.clamp(0.25, 1.35);
    Rgb([
        (f32::from(rgb[0]) * f).min(255.0) as u8,
        (f32::from(rgb[1]) * f).min(255.0) as u8,
        (f32::from(rgb[2]) * f).min(255.0) as u8,
    ])
}

/// Eye-level view from a road column, the height a joining player stands at.
#[must_use]
pub fn render_eye_level(
    plan: &TownPlan,
    volume: &VolumeSink,
    x: i32,
    z: i32,
    look: (f64, f64, f64),
) -> RgbImage {
    const W: u32 = 640;
    const H: u32 = 360;
    const FOV: f64 = 1.1;
    let ground = volume
        .top(x, z)
        .map_or_else(|| plan.heights.height(x, z), |(y, _)| y);
    let mut ox = f64::from(x) + 0.5;
    let oy = f64::from(ground) + 1.62;
    let mut oz = f64::from(z) + 0.5;
    let mut fx = look.0;
    let mut fy = look.1;
    let mut fz = look.2;
    let flen = fx.hypot(fz).max(0.001);
    fx /= flen;
    fy = fy.clamp(-0.6, 0.6);
    fz /= flen;
    // Step out of a solid so a banner or house column does not fill the frame.
    for _ in 0..12 {
        if volume
            .get(ox.floor() as i32, oy.floor() as i32, oz.floor() as i32)
            .is_none_or(BlockState::is_air)
        {
            break;
        }
        ox += fx;
        oz += fz;
    }
    let rx = -fz;
    let rz = fx;
    let mut img = ImageBuffer::from_pixel(W, H, Rgb([168u8, 198, 230]));
    let aspect = f64::from(W) / f64::from(H);
    for py in 0..H {
        for px in 0..W {
            let u = (f64::from(px) / f64::from(W) - 0.5) * FOV * aspect;
            let v = (0.5 - f64::from(py) / f64::from(H)) * FOV;
            let mut dx = fx + rx * u;
            let mut dy = fy + v;
            let mut dz = fz + rz * u;
            let dlen = (dx * dx + dy * dy + dz * dz).sqrt().max(0.001);
            dx /= dlen;
            dy /= dlen;
            dz /= dlen;
            if let Some((rgb, dist)) = ray_hit(volume, ox, oy, oz, dx, dy, dz) {
                let fog = (1.0 - (dist / 96.0).clamp(0.0, 1.0)) as f32;
                let shade_l = 0.55 + 0.45 * fog;
                img.put_pixel(px, py, shade(rgb, shade_l));
            }
        }
    }
    img
}

fn ray_hit(
    volume: &VolumeSink,
    ox: f64,
    oy: f64,
    oz: f64,
    dx: f64,
    dy: f64,
    dz: f64,
) -> Option<([u8; 3], f64)> {
    let mut x = ox.floor() as i32;
    let mut y = oy.floor() as i32;
    let mut z = oz.floor() as i32;
    let step_x = if dx > 0.0 { 1 } else { -1 };
    let step_y = if dy > 0.0 { 1 } else { -1 };
    let step_z = if dz > 0.0 { 1 } else { -1 };
    let t_delta_x = if dx.abs() < 1e-9 {
        f64::INFINITY
    } else {
        (1.0 / dx).abs()
    };
    let t_delta_y = if dy.abs() < 1e-9 {
        f64::INFINITY
    } else {
        (1.0 / dy).abs()
    };
    let t_delta_z = if dz.abs() < 1e-9 {
        f64::INFINITY
    } else {
        (1.0 / dz).abs()
    };
    let mut t_max_x = if dx.abs() < 1e-9 {
        f64::INFINITY
    } else if dx > 0.0 {
        (x as f64 + 1.0 - ox) / dx
    } else {
        (x as f64 - ox) / dx
    };
    let mut t_max_y = if dy.abs() < 1e-9 {
        f64::INFINITY
    } else if dy > 0.0 {
        (y as f64 + 1.0 - oy) / dy
    } else {
        (y as f64 - oy) / dy
    };
    let mut t_max_z = if dz.abs() < 1e-9 {
        f64::INFINITY
    } else if dz > 0.0 {
        (z as f64 + 1.0 - oz) / dz
    } else {
        (z as f64 - oz) / dz
    };
    for _ in 0..180 {
        if let Some(state) = volume.get(x, y, z)
            && !state.is_air()
        {
            let t = t_max_x.min(t_max_y).min(t_max_z);
            return Some((block_rgb(state), t.max(0.0)));
        }
        if t_max_x < t_max_y {
            if t_max_x < t_max_z {
                x += step_x;
                t_max_x += t_delta_x;
            } else {
                z += step_z;
                t_max_z += t_delta_z;
            }
        } else if t_max_y < t_max_z {
            y += step_y;
            t_max_y += t_delta_y;
        } else {
            z += step_z;
            t_max_z += t_delta_z;
        }
        if t_max_x.min(t_max_y).min(t_max_z) > 96.0 {
            break;
        }
    }
    None
}

/// Top-down map: block color plus a strong hillshade and 4-block contours.
#[must_use]
pub fn render_topdown(plan: &TownPlan, volume: &VolumeSink) -> RgbImage {
    render_topdown_rect_at(plan, volume, plan.bounds, 3)
}

fn render_topdown_rect(plan: &TownPlan, volume: &VolumeSink, rect: Rect) -> RgbImage {
    render_topdown_rect_at(plan, volume, rect, 6)
}

const CONTOUR_STEP: i32 = 4;

fn volume_y(volume: &VolumeSink, x: i32, z: i32, fallback: i32) -> i32 {
    volume.top(x, z).map_or(fallback, |(y, _)| y)
}

fn lambert_hillshade(n: i32, s: i32, e: i32, w: i32) -> f32 {
    let dzdx = (e - w) as f32 * 0.5;
    let dzdz = (n - s) as f32 * 0.5;
    let nx = -dzdx;
    let ny = 1.6;
    let nz = -dzdz;
    let inv = (nx * nx + ny * ny + nz * nz).sqrt().max(1.0e-4);
    // Light from the north-west, 45°.
    (nx * 0.5 + ny * 0.75 + nz * 0.45) / inv
}

fn contour_edge(y: i32, n: i32, w: i32) -> bool {
    let band = y.div_euclid(CONTOUR_STEP);
    band != n.div_euclid(CONTOUR_STEP) || band != w.div_euclid(CONTOUR_STEP)
}

fn scale_raw(raw: &RgbImage, scale: u32) -> RgbImage {
    let scale = scale.max(1);
    let w = raw.width();
    let h = raw.height();
    let mut scaled = ImageBuffer::new(w.max(1) * scale, h.max(1) * scale);
    for y in 0..h.max(1) {
        for x in 0..w.max(1) {
            let p = *raw.get_pixel(x, y);
            for sy in 0..scale {
                for sx in 0..scale {
                    scaled.put_pixel(x * scale + sx, y * scale + sy, p);
                }
            }
        }
    }
    scaled
}

fn hypsometric(y: i32, sea: i32) -> [u8; 3] {
    let t = ((y - sea) as f32 / 48.0).clamp(0.0, 1.0);
    let r = (70.0 + t * 140.0) as u8;
    let g = (130.0 - t * 50.0) as u8;
    let b = (55.0 + t * 20.0) as u8;
    if y <= sea { [40, 80, 140] } else { [r, g, b] }
}

fn cutfill_rgb(delta: i32) -> [u8; 3] {
    match delta {
        d if d <= -8 => [120, 8, 8],
        d if d <= -3 => [200, 40, 30],
        d if d <= -1 => [230, 140, 90],
        0 => [230, 230, 220],
        d if d <= 2 => [140, 180, 230],
        d if d <= 6 => [50, 90, 200],
        _ => [20, 30, 140],
    }
}

fn render_topdown_rect_at(
    _plan: &TownPlan,
    volume: &VolumeSink,
    rect: Rect,
    scale: u32,
) -> RgbImage {
    let w = rect.width() as u32;
    let h = rect.depth() as u32;
    let mut raw: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::new(w.max(1), h.max(1));
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            let px = (x - rect.min_x) as u32;
            let pz = (z - rect.min_z) as u32;
            let Some((y, state)) = volume.top(x, z) else {
                raw.put_pixel(px, pz, Rgb([20, 20, 30]));
                continue;
            };
            let n = volume_y(volume, x, z - 1, y);
            let s = volume_y(volume, x, z + 1, y);
            let e = volume_y(volume, x + 1, z, y);
            let west = volume_y(volume, x - 1, z, y);
            let shade_k = 0.42 + 0.78 * lambert_hillshade(n, s, e, west);
            let mut rgb = shade(block_rgb(state), shade_k);
            if contour_edge(y, n, west) {
                rgb = shade([rgb.0[0], rgb.0[1], rgb.0[2]], 0.55);
            }
            raw.put_pixel(px, pz, rgb);
        }
    }
    scale_raw(&raw, scale)
}

fn render_natural_rect(plan: &TownPlan, rect: Rect, scale: u32) -> RgbImage {
    let w = rect.width() as u32;
    let h = rect.depth() as u32;
    let sea = plan.heights.sea_level;
    let mut raw: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::new(w.max(1), h.max(1));
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            let px = (x - rect.min_x) as u32;
            let pz = (z - rect.min_z) as u32;
            let y = plan.heights.height(x, z);
            let n = plan.heights.height(x, z - 1);
            let s = plan.heights.height(x, z + 1);
            let e = plan.heights.height(x + 1, z);
            let west = plan.heights.height(x - 1, z);
            let shade_k = 0.42 + 0.78 * lambert_hillshade(n, s, e, west);
            let mut rgb = shade(hypsometric(y, sea), shade_k);
            if contour_edge(y, n, west) {
                rgb = shade([rgb.0[0], rgb.0[1], rgb.0[2]], 0.52);
            }
            raw.put_pixel(px, pz, rgb);
        }
    }
    scale_raw(&raw, scale)
}

fn render_cutfill_rect(plan: &TownPlan, volume: &VolumeSink, rect: Rect, scale: u32) -> RgbImage {
    let w = rect.width() as u32;
    let h = rect.depth() as u32;
    let mut raw: ImageBuffer<Rgb<u8>, Vec<u8>> = ImageBuffer::new(w.max(1), h.max(1));
    for z in rect.min_z..=rect.max_z {
        for x in rect.min_x..=rect.max_x {
            let px = (x - rect.min_x) as u32;
            let pz = (z - rect.min_z) as u32;
            let natural = plan.heights.height(x, z) - 1;
            let stamped = volume.top(x, z).map_or(natural, |(y, _)| y);
            let mut rgb = shade(cutfill_rgb(stamped - natural), 1.0);
            let y = plan.heights.height(x, z);
            let n = plan.heights.height(x, z - 1);
            let west = plan.heights.height(x - 1, z);
            if contour_edge(y, n, west) {
                rgb = shade([rgb.0[0], rgb.0[1], rgb.0[2]], 0.6);
            }
            raw.put_pixel(px, pz, rgb);
        }
    }
    scale_raw(&raw, scale)
}

fn stitch_panels(images: &[&RgbImage], labels: &[&str]) -> RgbImage {
    let gap = 8u32;
    let label_h = 28u32;
    let height = images.iter().map(|img| img.height()).max().unwrap_or(8) + label_h;
    let width = images
        .iter()
        .map(|img| img.width())
        .sum::<u32>()
        .saturating_add(gap * images.len().saturating_sub(1) as u32)
        .max(8);
    let mut out = ImageBuffer::from_pixel(width, height, Rgb([24u8, 26, 32]));
    let mut x = 0u32;
    for (i, img) in images.iter().enumerate() {
        for py in 0..img.height() {
            for px in 0..img.width() {
                out.put_pixel(x + px, py + label_h, *img.get_pixel(px, py));
            }
        }
        if let Some(label) = labels.get(i) {
            blit_text(&mut out, x as i32 + 6, 6, label, Rgb([240, 236, 220]));
        }
        x += img.width() + gap;
    }
    out
}

/// 3/4 isometric voxel view with face lighting.
#[must_use]
pub fn render_iso(
    volume: &VolumeSink,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
    tile: i32,
    pitch: i32,
) -> RgbImage {
    render_iso_view(
        volume,
        min_x,
        min_z,
        max_x,
        max_z,
        tile,
        pitch,
        |_, _, _| true,
        None,
        false,
        0,
    )
}

/// Isometric view that keeps only voxels matching `keep`.
#[must_use]
pub fn render_iso_cut(
    volume: &VolumeSink,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
    tile: i32,
    pitch: i32,
    keep: impl Fn(i32, i32, i32) -> bool,
) -> RgbImage {
    render_iso_view(
        volume, min_x, min_z, max_x, max_z, tile, pitch, keep, None, false, 0,
    )
}

fn render_iso_view(
    volume: &VolumeSink,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
    tile: i32,
    pitch: i32,
    keep: impl Fn(i32, i32, i32) -> bool,
    title: Option<&str>,
    fill_light: bool,
    rot: u8,
) -> RgbImage {
    let Some((bx0, by0, bz0, bx1, by1, bz1)) =
        occupied_bounds(volume, min_x, max_x, min_z, max_z, &keep)
    else {
        return ImageBuffer::from_pixel(8, 8, Rgb([168u8, 198, 230]));
    };
    let min_x = bx0 - 1;
    let max_x = bx1 + 1;
    let min_z = bz0 - 1;
    let max_z = bz1 + 1;
    let min_y = by0 - 1;
    let max_y = by1 + 1;
    let span_x = max_x - min_x + 1;
    let span_z = max_z - min_z + 1;
    let span_y = max_y - min_y + 1;
    let (span_lx, span_lz) = if rot % 2 == 1 {
        (span_z, span_x)
    } else {
        (span_x, span_z)
    };
    let tile = if tile <= 0 {
        let span = (span_lx + span_lz).max(1);
        ((1600 - 8) / span).clamp(12, 28)
    } else {
        tile.max(2)
    };
    let tw = tile;
    let th = (tile / (1 + pitch.max(1))).max(1);
    let label_h = if title.is_some() { 28 } else { 0 };
    let width = ((span_lx + span_lz) * tw + 8) as u32;
    let height = ((span_lx + span_lz) * th + span_y * tile + 8 + label_h) as u32;
    let origin_x = span_lz * tw + 4;
    let origin_y = span_y * tile + 4 + label_h;
    let mut image = ImageBuffer::from_pixel(width.max(1), height.max(1), Rgb([168u8, 198, 230]));
    let light = if fill_light { 1.18 } else { 1.0 };
    let mut paint = |x: i32, z: i32| {
        let top_y = volume.top(x, z).map_or(min_y, |(y, _)| y);
        let draw_min = column_draw_min(volume, x, z, top_y, min_y);
        for y in draw_min.max(min_y)..=max_y {
            if !keep(x, y, z) {
                continue;
            }
            let Some(state) = volume.get(x, y, z) else {
                continue;
            };
            if state.is_air() {
                continue;
            }
            let rgb = block_rgb(state);
            let (lx, lz) = iso_local(rot, x, z, min_x, min_z, max_x, max_z);
            let ly = y - min_y;
            let sx = origin_x + (lx - lz) * tw;
            let sy = origin_y + (lx + lz) * th - ly * tile;
            let occl = if fill_light {
                0.92
            } else {
                occlusion(volume, x, y, z)
            };
            draw_cube(&mut image, sx, sy, tw, th, tile, rgb, occl * light);
        }
    };
    match rot % 4 {
        0 => {
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    paint(x, z);
                }
            }
        }
        1 => {
            for z in min_z..=max_z {
                for x in (min_x..=max_x).rev() {
                    paint(x, z);
                }
            }
        }
        2 => {
            for z in (min_z..=max_z).rev() {
                for x in (min_x..=max_x).rev() {
                    paint(x, z);
                }
            }
        }
        _ => {
            for z in (min_z..=max_z).rev() {
                for x in min_x..=max_x {
                    paint(x, z);
                }
            }
        }
    }
    if let Some(title) = title {
        blit_label(&mut image, title);
    }
    image
}

fn render_iso_on_terrain(
    plan: &TownPlan,
    volume: &VolumeSink,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
    title: Option<&str>,
    rot: u8,
) -> RgbImage {
    render_iso_true_height(plan, volume, min_x, min_z, max_x, max_z, title, rot)
}

/// Iso from the true lowest terrain Y in the crop. No per-column skin and no Y normalisation.
fn render_iso_true_height(
    plan: &TownPlan,
    volume: &VolumeSink,
    min_x: i32,
    min_z: i32,
    max_x: i32,
    max_z: i32,
    title: Option<&str>,
    rot: u8,
) -> RgbImage {
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for z in min_z..=max_z {
        for x in min_x..=max_x {
            let h = plan.heights.height(x, z);
            min_y = min_y.min(h);
            max_y = max_y.max(h);
            if let Some((top, _)) = volume.top(x, z) {
                max_y = max_y.max(top);
            }
        }
    }
    if min_y == i32::MAX {
        return ImageBuffer::from_pixel(8, 8, Rgb([168u8, 198, 230]));
    }
    min_y -= 1;
    max_y += 1;
    let span_x = max_x - min_x + 1;
    let span_z = max_z - min_z + 1;
    let span_y = max_y - min_y + 1;
    let (span_lx, span_lz) = if rot % 2 == 1 {
        (span_z, span_x)
    } else {
        (span_x, span_z)
    };
    let span = (span_lx + span_lz).max(1);
    let tile = ((1600 - 8) / span).clamp(8, 20);
    let tw = tile;
    let th = (tile / 2).max(1);
    let label_h = if title.is_some() { 28 } else { 0 };
    let width = ((span_lx + span_lz) * tw + 8) as u32;
    let height = ((span_lx + span_lz) * th + span_y * tile + 8 + label_h) as u32;
    let origin_x = span_lz * tw + 4;
    let origin_y = span_y * tile + 4 + label_h;
    let mut image = ImageBuffer::from_pixel(width.max(1), height.max(1), Rgb([168u8, 198, 230]));
    let dirt = Block::DIRT.default_state;
    let sample = |x: i32, y: i32, z: i32| -> Option<&BlockState> {
        if !(min_x..=max_x).contains(&x) || !(min_z..=max_z).contains(&z) {
            return None;
        }
        if let Some(state) = volume.get(x, y, z).filter(|s| !s.is_air()) {
            return Some(state);
        }
        (y < plan.heights.height(x, z)).then_some(dirt)
    };
    let mut paint = |x: i32, z: i32| {
        let top = volume
            .top(x, z)
            .map_or_else(|| plan.heights.height(x, z), |(y, _)| y);
        for y in min_y..=top {
            let Some(state) = sample(x, y, z) else {
                continue;
            };
            let above = sample(x, y + 1, z);
            let side = Dir::ALL
                .iter()
                .any(|dir| sample(x + dir.dx(), y, z + dir.dz()).is_none());
            if above.is_some() && !side {
                continue;
            }
            let rgb = block_rgb(state);
            let (lx, lz) = iso_local(rot, x, z, min_x, min_z, max_x, max_z);
            let ly = y - min_y;
            let sx = origin_x + (lx - lz) * tw;
            let sy = origin_y + (lx + lz) * th - ly * tile;
            draw_cube(&mut image, sx, sy, tw, th, tile, rgb, 1.0);
        }
    };
    match rot % 4 {
        0 => {
            for z in min_z..=max_z {
                for x in min_x..=max_x {
                    paint(x, z);
                }
            }
        }
        1 => {
            for z in min_z..=max_z {
                for x in (min_x..=max_x).rev() {
                    paint(x, z);
                }
            }
        }
        2 => {
            for z in (min_z..=max_z).rev() {
                for x in (min_x..=max_x).rev() {
                    paint(x, z);
                }
            }
        }
        _ => {
            for z in (min_z..=max_z).rev() {
                for x in min_x..=max_x {
                    paint(x, z);
                }
            }
        }
    }
    if let Some(title) = title {
        blit_label(&mut image, title);
    }
    image
}

fn profile_across(
    gate: (i32, i32),
    keep: (i32, i32),
    mid: (i32, i32),
    half: i32,
) -> ((i32, i32), (i32, i32)) {
    let dx = keep.0 - gate.0;
    let dz = keep.1 - gate.1;
    let len = isqrt(dx, dz).max(1);
    let ux = -dz;
    let uz = dx;
    (
        (mid.0 + ux * half / len, mid.1 + uz * half / len),
        (mid.0 - ux * half / len, mid.1 - uz * half / len),
    )
}

fn render_ridge_profile(
    plan: &TownPlan,
    volume: &VolumeSink,
    a: (i32, i32),
    b: (i32, i32),
    title: &str,
) -> RgbImage {
    let points = bresenham(a.0, a.1, b.0, b.1);
    let dirt = Block::DIRT.default_state;
    let stone = Block::STONE.default_state;
    let mut min_y = i32::MAX;
    let mut max_y = i32::MIN;
    for &(x, z) in &points {
        let h = plan.heights.height(x, z);
        min_y = min_y.min(h);
        max_y = max_y.max(h);
        if let Some((top, _)) = volume.top(x, z) {
            max_y = max_y.max(top);
        }
    }
    if points.is_empty() || min_y == i32::MAX {
        return ImageBuffer::from_pixel(8, 8, Rgb([168u8, 198, 230]));
    }
    min_y -= 4;
    max_y += 4;
    let along = points.len() as i32;
    let span_y = (max_y - min_y + 1).max(1);
    let scale = ((1100 / along.max(1)).clamp(4, 10)) as u32;
    let label_h = 28u32;
    let axis_w = 36u32;
    let width = along as u32 * scale + 8 + axis_w;
    let height = span_y as u32 * scale + 8 + label_h;
    let mut image = ImageBuffer::from_pixel(width, height, Rgb([168u8, 198, 230]));
    for (i, &(x, z)) in points.iter().enumerate() {
        let h = plan.heights.height(x, z);
        for y in min_y..=max_y {
            let state = volume.get(x, y, z).filter(|s| !s.is_air()).or_else(|| {
                if y < h - 2 {
                    Some(stone)
                } else if y < h {
                    Some(dirt)
                } else {
                    None
                }
            });
            let Some(state) = state else {
                continue;
            };
            let rgb = if y == h {
                [48, 32, 24]
            } else {
                block_rgb(state)
            };
            let px = axis_w + (i as u32) * scale + 4;
            let py = ((max_y - y) as u32) * scale + 4 + label_h;
            for sy in 0..scale {
                for sx in 0..scale {
                    image.put_pixel(px + sx, py + sy, Rgb(rgb));
                }
            }
        }
    }
    blit_label(&mut image, title);
    let mut y = min_y;
    while y <= max_y {
        let py = (max_y - y) * scale as i32 + 4 + label_h as i32;
        blit_text(&mut image, 4, py, &format!("{y}"), Rgb([40, 40, 48]));
        y += 8;
    }
    image
}

fn render_height_histogram(hist: &std::collections::BTreeMap<i32, usize>, title: &str) -> RgbImage {
    if hist.is_empty() {
        return ImageBuffer::from_pixel(8, 8, Rgb([168u8, 198, 230]));
    }
    let y_min = *hist.keys().next().unwrap_or(&0);
    let y_max = *hist.keys().next_back().unwrap_or(&0);
    let peak = hist.values().copied().max().unwrap_or(1).max(1);
    let bars = (y_max - y_min + 1).max(1) as u32;
    let bar_w = 14u32;
    let chart_h = 220u32;
    let label_h = 28u32;
    let axis_h = 20u32;
    let width = bars * bar_w + 48;
    let height = chart_h + label_h + axis_h + 16;
    let mut image = ImageBuffer::from_pixel(width, height, Rgb([236u8, 232, 220]));
    for (i, y) in (y_min..=y_max).enumerate() {
        let n = hist.get(&y).copied().unwrap_or(0) as u32;
        let h = ((n * (chart_h - 8)) / peak as u32).max(u32::from(n > 0));
        let px = 40 + i as u32 * bar_w;
        let py = label_h + 8 + (chart_h - 8 - h);
        let color = Rgb([86u8, 138, 72]);
        for sy in 0..h {
            for sx in 1..bar_w.saturating_sub(1) {
                image.put_pixel(px + sx, py + sy, color);
            }
        }
        if y % 4 == 0 || y == y_min || y == y_max {
            blit_text(
                &mut image,
                px as i32,
                (label_h + chart_h + 4) as i32,
                &format!("{y}"),
                Rgb([40, 40, 48]),
            );
        }
    }
    blit_label(&mut image, title);
    image
}

fn occupied_bounds(
    volume: &VolumeSink,
    min_x: i32,
    max_x: i32,
    min_z: i32,
    max_z: i32,
    keep: &impl Fn(i32, i32, i32) -> bool,
) -> Option<(i32, i32, i32, i32, i32, i32)> {
    let mut found = false;
    let mut x0 = i32::MAX;
    let mut x1 = i32::MIN;
    let mut y0 = i32::MAX;
    let mut y1 = i32::MIN;
    let mut z0 = i32::MAX;
    let mut z1 = i32::MIN;
    for z in min_z..=max_z {
        for x in min_x..=max_x {
            if let Some((top, _)) = volume.top(x, z) {
                let draw_min = column_draw_min(volume, x, z, top, volume.min_y);
                for y in draw_min..=top {
                    if !keep(x, y, z) {
                        continue;
                    }
                    let Some(state) = volume.get(x, y, z) else {
                        continue;
                    };
                    if state.is_air() {
                        continue;
                    }
                    found = true;
                    x0 = x0.min(x);
                    x1 = x1.max(x);
                    y0 = y0.min(y);
                    y1 = y1.max(y);
                    z0 = z0.min(z);
                    z1 = z1.max(z);
                }
            }
        }
    }
    found.then_some((x0, y0, z0, x1, y1, z1))
}

fn blit_label(image: &mut RgbImage, title: &str) {
    let w = image.width();
    let lines: Vec<&str> = title.lines().collect();
    let bar = 10 + 16 * lines.len().max(1) as u32;
    if w == 0 || image.height() < bar {
        return;
    }
    for y in 0..bar {
        for x in 0..w {
            image.put_pixel(x, y, Rgb([28, 32, 40]));
        }
    }
    for (i, line) in lines.iter().enumerate() {
        blit_text(image, 8, 6 + i as i32 * 16, line, Rgb([240, 236, 220]));
    }
}

fn blit_text(image: &mut RgbImage, x0: i32, y0: i32, text: &str, color: Rgb<u8>) {
    let mut x = x0;
    let w = image.width() as i32;
    let h = image.height() as i32;
    for ch in text.chars() {
        let bits = glyph(ch);
        for (row, mask) in bits.iter().enumerate() {
            for col in 0..5 {
                if mask & (1 << (4 - col)) != 0 {
                    for dy in 0..2 {
                        for dx in 0..2 {
                            let px = x + col * 2 + dx;
                            let py = y0 + row as i32 * 2 + dy;
                            if px >= 0 && py >= 0 && px < w && py < h {
                                image.put_pixel(px as u32, py as u32, color);
                            }
                        }
                    }
                }
            }
        }
        x += 12;
        if x > w - 12 {
            break;
        }
    }
}

fn glyph(ch: char) -> [u8; 7] {
    match ch.to_ascii_uppercase() {
        'A' => [
            0b01110, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'B' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10001, 0b10001, 0b11110,
        ],
        'C' => [
            0b01110, 0b10001, 0b10000, 0b10000, 0b10000, 0b10001, 0b01110,
        ],
        'D' => [
            0b11110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b11110,
        ],
        'E' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b11111,
        ],
        'F' => [
            0b11111, 0b10000, 0b10000, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'G' => [
            0b01110, 0b10001, 0b10000, 0b10111, 0b10001, 0b10001, 0b01110,
        ],
        'H' => [
            0b10001, 0b10001, 0b10001, 0b11111, 0b10001, 0b10001, 0b10001,
        ],
        'I' => [
            0b01110, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        'J' => [
            0b00111, 0b00010, 0b00010, 0b00010, 0b00010, 0b10010, 0b01100,
        ],
        'K' => [
            0b10001, 0b10010, 0b10100, 0b11000, 0b10100, 0b10010, 0b10001,
        ],
        'L' => [
            0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b10000, 0b11111,
        ],
        'M' => [
            0b10001, 0b11011, 0b10101, 0b10101, 0b10001, 0b10001, 0b10001,
        ],
        'N' => [
            0b10001, 0b11001, 0b10101, 0b10011, 0b10001, 0b10001, 0b10001,
        ],
        'O' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'P' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10000, 0b10000, 0b10000,
        ],
        'Q' => [
            0b01110, 0b10001, 0b10001, 0b10001, 0b10101, 0b10010, 0b01101,
        ],
        'R' => [
            0b11110, 0b10001, 0b10001, 0b11110, 0b10100, 0b10010, 0b10001,
        ],
        'S' => [
            0b01111, 0b10000, 0b10000, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        'T' => [
            0b11111, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'U' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        'V' => [
            0b10001, 0b10001, 0b10001, 0b10001, 0b10001, 0b01010, 0b00100,
        ],
        'W' => [
            0b10001, 0b10001, 0b10001, 0b10101, 0b10101, 0b10101, 0b01010,
        ],
        'X' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b01010, 0b10001, 0b10001,
        ],
        'Y' => [
            0b10001, 0b10001, 0b01010, 0b00100, 0b00100, 0b00100, 0b00100,
        ],
        'Z' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b10000, 0b11111,
        ],
        '0' => [
            0b01110, 0b10001, 0b10011, 0b10101, 0b11001, 0b10001, 0b01110,
        ],
        '1' => [
            0b00100, 0b01100, 0b00100, 0b00100, 0b00100, 0b00100, 0b01110,
        ],
        '2' => [
            0b01110, 0b10001, 0b00001, 0b00010, 0b00100, 0b01000, 0b11111,
        ],
        '3' => [
            0b11110, 0b00001, 0b00001, 0b01110, 0b00001, 0b00001, 0b11110,
        ],
        '4' => [
            0b00010, 0b00110, 0b01010, 0b10010, 0b11111, 0b00010, 0b00010,
        ],
        '5' => [
            0b11111, 0b10000, 0b11110, 0b00001, 0b00001, 0b10001, 0b01110,
        ],
        '6' => [
            0b01110, 0b10000, 0b11110, 0b10001, 0b10001, 0b10001, 0b01110,
        ],
        '7' => [
            0b11111, 0b00001, 0b00010, 0b00100, 0b01000, 0b01000, 0b01000,
        ],
        '8' => [
            0b01110, 0b10001, 0b10001, 0b01110, 0b10001, 0b10001, 0b01110,
        ],
        '9' => [
            0b01110, 0b10001, 0b10001, 0b01111, 0b00001, 0b00001, 0b01110,
        ],
        '-' => [
            0b00000, 0b00000, 0b00000, 0b11111, 0b00000, 0b00000, 0b00000,
        ],
        '.' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100,
        ],
        ',' => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00100, 0b00100, 0b01000,
        ],
        ':' => [
            0b00000, 0b00100, 0b00100, 0b00000, 0b00100, 0b00100, 0b00000,
        ],
        '+' => [
            0b00000, 0b00100, 0b00100, 0b11111, 0b00100, 0b00100, 0b00000,
        ],
        '/' => [
            0b00001, 0b00010, 0b00010, 0b00100, 0b01000, 0b01000, 0b10000,
        ],
        '·' | '*' => [
            0b00000, 0b00000, 0b00100, 0b01110, 0b00100, 0b00000, 0b00000,
        ],
        _ => [
            0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000, 0b00000,
        ],
    }
}

fn column_draw_min(volume: &VolumeSink, x: i32, z: i32, top_y: i32, min_y: i32) -> i32 {
    let mut vis = top_y;
    let mut ground_run = 0;
    let stop = (top_y - 48).max(min_y);
    let mut y = top_y;
    while y >= stop {
        if let Some(state) = volume.get(x, y, z)
            && !state.is_air()
        {
            vis = y;
            if is_natural_ground(state) {
                ground_run += 1;
                if ground_run >= 3 {
                    break;
                }
            } else {
                ground_run = 0;
            }
        }
        y -= 1;
    }
    vis
}

fn is_natural_ground(state: &BlockState) -> bool {
    let id = Block::from_state_id(state.id).id;
    id == Block::GRASS_BLOCK.id
        || id == Block::DIRT.id
        || id == Block::DIRT_PATH.id
        || id == Block::FARMLAND.id
        || id == Block::STONE.id
        || id == Block::GRAVEL.id
        || id == Block::SAND.id
        || id == Block::RED_SAND.id
        || id == Block::WATER.id
        || id == Block::SNOW.id
        || id == Block::SNOW_BLOCK.id
        || id == Block::POWDER_SNOW.id
        || id == Block::DEEPSLATE.id
        || id == Block::TUFF.id
        || id == Block::CLAY.id
        || id == Block::MUD.id
        || id == Block::GRANITE.id
        || id == Block::DIORITE.id
        || id == Block::ANDESITE.id
        || id == Block::POLISHED_ANDESITE.id
}

fn occlusion(volume: &VolumeSink, x: i32, y: i32, z: i32) -> f32 {
    let mut n = 0;
    if volume.get(x, y + 1, z).is_some() {
        n += 1;
    }
    if volume.get(x - 1, y, z).is_some() {
        n += 1;
    }
    if volume.get(x, y, z - 1).is_some() {
        n += 1;
    }
    1.0 - 0.08 * n as f32
}

fn draw_cube(
    image: &mut RgbImage,
    sx: i32,
    sy: i32,
    tw: i32,
    th: i32,
    tile: i32,
    rgb: [u8; 3],
    occl: f32,
) {
    let w = image.width() as i32;
    let h = image.height() as i32;
    // Top face
    for dz in 0..th {
        for dx in -tw + dz..=tw - dz {
            put(image, w, h, sx + dx, sy + dz, shade(rgb, 1.15 * occl));
        }
        for dx in -tw + dz..=tw - dz {
            put(
                image,
                w,
                h,
                sx + dx,
                sy + th * 2 - dz,
                shade(rgb, 1.15 * occl),
            );
        }
    }
    // Left (west) face
    for y in 0..tile {
        for x in 0..tw {
            put(
                image,
                w,
                h,
                sx - tw + x,
                sy + th + y + x * th / tw.max(1),
                shade(rgb, 0.72 * occl),
            );
        }
    }
    // Right (south) face
    for y in 0..tile {
        for x in 0..tw {
            put(
                image,
                w,
                h,
                sx + x,
                sy + th + y + (tw - 1 - x) * th / tw.max(1),
                shade(rgb, 0.88 * occl),
            );
        }
    }
}

fn put(image: &mut RgbImage, w: i32, h: i32, x: i32, y: i32, color: Rgb<u8>) {
    if x < 0 || y < 0 || x >= w || y >= h {
        return;
    }
    image.put_pixel(x as u32, y as u32, color);
}
