//! `map.toml` plus the fallback 4v4v4v4 arena generator.

use std::path::Path;

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::arena::Arena;
use crate::catalog::BwBlock;
use crate::generators::Generator;
use crate::team::TeamColor;

pub const BUNDLED: [&str; 4] = ["dreamgrove", "eastwood", "lectus", "aquarium"];

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct Vec3 {
    pub x: f64,
    pub y: f64,
    pub z: f64,
}

impl Vec3 {
    #[must_use]
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    #[must_use]
    pub const fn xyz(&self) -> (f64, f64, f64) {
        (self.x, self.y, self.z)
    }

    #[must_use]
    pub fn block(&self) -> (i32, i32, i32) {
        (
            self.x.floor() as i32,
            self.y.floor() as i32,
            self.z.floor() as i32,
        )
    }

    #[must_use]
    pub fn distance_sq(self, x: f64, y: f64, z: f64) -> f64 {
        let dx = self.x - x;
        let dy = self.y - y;
        let dz = self.z - z;
        dx * dx + dy * dy + dz * dz
    }
}

impl Default for Vec3 {
    fn default() -> Self {
        Self::new(0.0, 70.0, 0.0)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TeamSpot {
    pub spawn: Vec3,
    pub bed: Vec3,
    pub forge: Vec3,
    pub shop: Vec3,
    pub upgrades: Vec3,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shop_yaw: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upgrades_yaw: Option<f32>,
}

impl TeamSpot {
    fn island(offset: (f64, f64), y: f64) -> Self {
        let (x, z) = offset;
        Self {
            spawn: Vec3::new(x, y + 1.0, z),
            bed: Vec3::new(x, y + 1.0, z + 4.0),
            forge: Vec3::new(x, y + 1.0, z - 3.0),
            shop: Vec3::new(x + 3.0, y + 1.0, z),
            upgrades: Vec3::new(x - 3.0, y + 1.0, z),
            shop_yaw: None,
            upgrades_yaw: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapConfig {
    pub name: String,
    pub author: String,
    pub void_y: i32,
    pub lobby: Vec3,
    pub build_min: Vec3,
    pub build_max: Vec3,
    pub red: TeamSpot,
    pub blue: TeamSpot,
    pub green: TeamSpot,
    pub yellow: TeamSpot,
    pub diamonds: Vec<Vec3>,
    pub emeralds: Vec<Vec3>,
    #[serde(default)]
    pub fast_iron: bool,
    /// When true, Anvil load keeps `map.toml` pads as written (no discover snap).
    #[serde(default)]
    pub annotated: bool,
}

impl MapConfig {
    #[must_use]
    pub fn team(&self, color: TeamColor) -> &TeamSpot {
        match color {
            TeamColor::Red => &self.red,
            TeamColor::Blue => &self.blue,
            TeamColor::Green => &self.green,
            TeamColor::Yellow => &self.yellow,
        }
    }

    pub fn team_mut(&mut self, color: TeamColor) -> &mut TeamSpot {
        match color {
            TeamColor::Red => &mut self.red,
            TeamColor::Blue => &mut self.blue,
            TeamColor::Green => &mut self.green,
            TeamColor::Yellow => &mut self.yellow,
        }
    }

    #[must_use]
    pub fn generators(&self) -> Vec<Generator> {
        let mut gens = Vec::new();
        for color in TeamColor::ALL {
            let f = &self.team(color).forge;
            gens.push(Generator::forge(color, f.x, f.y, f.z));
        }
        for d in &self.diamonds {
            gens.push(Generator::diamond(d.x, d.y, d.z));
        }
        for e in &self.emeralds {
            gens.push(Generator::emerald(e.x, e.y, e.z));
        }
        gens
    }

    pub fn from_toml(text: &str) -> Result<Self, toml::de::Error> {
        toml::from_str(text)
    }

    pub fn load_path(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        Self::from_toml(&text).map_err(|e| e.to_string())
    }

    #[must_use]
    pub fn bundled(name: &str) -> Option<Self> {
        let key = name.trim().to_ascii_lowercase();
        let toml = match key.as_str() {
            "dreamgrove" => include_str!("../maps/dreamgrove.toml"),
            "eastwood" => include_str!("../maps/eastwood.toml"),
            "lectus" => include_str!("../maps/lectus.toml"),
            "aquarium" => include_str!("../maps/aquarium.toml"),
            _ => return None,
        };
        Self::from_toml(toml).ok()
    }

    #[must_use]
    pub fn builtin() -> Self {
        classic_layout("builtin", 72.0, 36.0)
    }
}

/// Iconic 4v4v4v4 layout: four islands on the axes, diamonds on diagonals, emeralds at mid.
#[must_use]
pub fn classic_layout(name: &str, y: f64, radius: f64) -> MapConfig {
    MapConfig {
        name: name.to_string(),
        author: "pumpkin-bedwars".to_string(),
        void_y: 0,
        lobby: Vec3::new(0.0, y + 20.0, 0.0),
        build_min: Vec3::new(-radius * 2.0, y - 8.0, -radius * 2.0),
        build_max: Vec3::new(radius * 2.0, y + 40.0, radius * 2.0),
        red: TeamSpot::island((0.0, radius), y),
        blue: TeamSpot::island((0.0, -radius), y),
        green: TeamSpot::island((radius, 0.0), y),
        yellow: TeamSpot::island((-radius, 0.0), y),
        diamonds: vec![
            Vec3::new(radius * 0.45, y, radius * 0.45),
            Vec3::new(-radius * 0.45, y, radius * 0.45),
            Vec3::new(radius * 0.45, y, -radius * 0.45),
            Vec3::new(-radius * 0.45, y, -radius * 0.45),
        ],
        emeralds: vec![Vec3::new(2.0, y, 2.0), Vec3::new(-2.0, y, -2.0)],
        fast_iron: true,
        annotated: false,
    }
}

#[must_use]
pub fn generate_arena(map: &MapConfig) -> Arena {
    let mut blocks = FxHashMap::default();
    let y = map.red.spawn.y as i32 - 1;
    for color in TeamColor::ALL {
        let spawn = map.team(color).spawn.block();
        fill_island(&mut blocks, spawn.0, y, spawn.2, 8, color);
        let bed = map.team(color).bed.block();
        blocks.insert((bed.0, bed.1, bed.2), BwBlock::Bed(color));
        blocks.insert((bed.0, bed.1, bed.2 + 1), BwBlock::BedHead(color));
        let forge = map.team(color).forge.block();
        blocks.insert((forge.0, forge.1 - 1, forge.2), BwBlock::IronBlock);
    }
    for d in &map.diamonds {
        let p = d.block();
        fill_pad(&mut blocks, p.0, y, p.2, 3, BwBlock::DiamondBlock);
    }
    for e in &map.emeralds {
        let p = e.block();
        fill_pad(&mut blocks, p.0, y, p.2, 3, BwBlock::EmeraldBlock);
    }
    Arena::new(blocks, map.void_y)
}

fn fill_island(
    blocks: &mut FxHashMap<(i32, i32, i32), BwBlock>,
    cx: i32,
    y: i32,
    cz: i32,
    r: i32,
    color: TeamColor,
) {
    for dx in -r..=r {
        for dz in -r..=r {
            if dx * dx + dz * dz > r * r {
                continue;
            }
            blocks.insert((cx + dx, y, cz + dz), BwBlock::Sandstone);
            if dx.abs() > 2 || dz.abs() > 2 {
                blocks.insert((cx + dx, y - 1, cz + dz), BwBlock::Sandstone);
            }
            if dx.abs() == r || dz.abs() == r {
                blocks.insert((cx + dx, y + 1, cz + dz), BwBlock::Wool(color));
            }
        }
    }
}

fn fill_pad(
    blocks: &mut FxHashMap<(i32, i32, i32), BwBlock>,
    cx: i32,
    y: i32,
    cz: i32,
    r: i32,
    top: BwBlock,
) {
    for dx in -r..=r {
        for dz in -r..=r {
            blocks.insert((cx + dx, y, cz + dz), BwBlock::Stone);
        }
    }
    blocks.insert((cx, y + 1, cz), top);
}

/// Compact arena used by headless tests.
#[must_use]
pub fn builtin_map(name: &str) -> (MapConfig, Arena) {
    let mut map = classic_layout(name, 40.0, 18.0);
    map.void_y = 0;
    let arena = generate_arena(&map);
    (map, arena)
}

/// Named bundled configs (layout only; Hypixel `.mca` worlds overlay when fetched).
pub struct BundledMap {
    pub name: &'static str,
    pub config: MapConfig,
}

#[must_use]
pub fn bundled_maps() -> Vec<BundledMap> {
    BUNDLED
        .iter()
        .filter_map(|name| {
            MapConfig::bundled(name).map(|config| BundledMap {
                name: *name,
                config,
            })
        })
        .collect()
}

#[must_use]
pub fn resolve_map(name: &str, maps_dir: &Path) -> (MapConfig, Arena) {
    let key = name.trim().to_ascii_lowercase();
    if key == "builtin" || key == "fallback" {
        return builtin_map("builtin");
    }
    let dir = maps_dir.join(&key);
    if let Ok(cfg) = MapConfig::load_path(&dir.join("map.toml")) {
        if let Some(arena) = crate::anvil::try_load_arena(&dir, &cfg) {
            return finish_anvil(cfg, arena);
        }
        let arena = generate_arena(&cfg);
        return (cfg, arena);
    }
    if let Some(cfg) = MapConfig::bundled(&key) {
        if let Some(arena) = crate::anvil::try_load_arena(&dir, &cfg) {
            return finish_anvil(cfg, arena);
        }
        return (cfg.clone(), generate_arena(&cfg));
    }
    builtin_map(&key)
}

fn finish_anvil(cfg: MapConfig, mut arena: Arena) -> (MapConfig, Arena) {
    if cfg.annotated {
        crate::anvil::paint_team_beds(&mut arena, &cfg);
        arena.void_y = cfg.void_y;
        return (cfg, arena);
    }
    let mut cfg = crate::discover::discover(cfg, &arena);
    crate::discover::snap_shared_gens(&mut cfg, &mut arena);
    arena.void_y = cfg.void_y;
    (cfg, arena)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_has_four_beds() {
        let (map, arena) = builtin_map("t");
        for color in TeamColor::ALL {
            let bed = map.team(color).bed.block();
            assert!(arena.get(bed).is_bed());
        }
        assert_eq!(map.diamonds.len(), 4);
        assert!(!map.emeralds.is_empty());
    }

    #[test]
    fn bundled_toml_parses() {
        for name in BUNDLED {
            let cfg = MapConfig::bundled(name).expect(name);
            assert_eq!(cfg.name.to_ascii_lowercase(), name);
            assert_eq!(cfg.diamonds.len(), 4);
        }
    }

    #[test]
    fn bundled_eastwood_keeps_ryan_pads() {
        let cfg = MapConfig::bundled("eastwood").expect("eastwood");
        assert!(cfg.annotated);
        assert_eq!(cfg.void_y, 40);
        assert!((cfg.lobby.y - 118.0).abs() < 0.01);
        assert!((cfg.red.shop.x + 5.5).abs() < 0.01);
        assert!((cfg.red.shop.z - 70.5).abs() < 0.01);
        assert!((cfg.red.shop_yaw.unwrap() + 116.565).abs() < 0.02);
        assert!((cfg.blue.upgrades.x + 5.5).abs() < 0.01);
        assert_eq!(cfg.diamonds.len(), 4);
        assert_eq!(cfg.emeralds.len(), 4);
        assert!((cfg.diamonds[0].x - 40.5).abs() < 0.01);
        assert!((cfg.emeralds[2].y - 77.0).abs() < 0.01);
    }

    #[test]
    fn annotated_anvil_map_toml_is_kept_verbatim() {
        let src = Path::new("/tmp/bedwars-maps/eastwood");
        if !src.join("region").is_dir() {
            return;
        }
        let tmp = tempfile::tempdir().expect("temp");
        let dest = tmp.path().join("eastwood");
        std::fs::create_dir_all(&dest).expect("dir");
        std::os::unix::fs::symlink(src.join("region"), dest.join("region")).expect("region link");
        let mut cfg = MapConfig::bundled("eastwood").expect("eastwood");
        cfg.annotated = true;
        cfg.void_y = 40;
        cfg.red.spawn = Vec3::new(0.5, 66.0, 77.5);
        cfg.red.forge = Vec3::new(0.5, 66.0, 88.5);
        cfg.red.shop = Vec3::new(12.5, 66.0, 99.5);
        cfg.red.shop_yaw = Some(-116.565);
        cfg.red.upgrades = Vec3::new(8.5, 66.0, 99.5);
        cfg.red.upgrades_yaw = Some(116.565);
        cfg.diamonds = vec![Vec3::new(11.5, 65.0, 11.5)];
        cfg.emeralds = vec![Vec3::new(7.5, 77.0, 7.5)];
        std::fs::write(
            dest.join("map.toml"),
            toml::to_string_pretty(&cfg).expect("toml"),
        )
        .expect("write");
        let (loaded, arena) = resolve_map("eastwood", tmp.path());
        assert!(loaded.annotated);
        assert_eq!(arena.void_y, 40);
        assert!((loaded.red.shop.x - 12.5).abs() < 1e-9);
        assert!((loaded.red.shop.z - 99.5).abs() < 1e-9);
        assert!((loaded.red.shop_yaw.unwrap() + 116.565).abs() < 0.02);
        assert!((loaded.red.upgrades.x - 8.5).abs() < 1e-9);
        assert!((loaded.red.upgrades_yaw.unwrap() - 116.565).abs() < 0.02);
        assert!((loaded.red.forge.z - 88.5).abs() < 1e-9);
        assert!((loaded.red.spawn.z - 77.5).abs() < 1e-9);
        assert_eq!(loaded.diamonds.len(), 1);
        assert!((loaded.diamonds[0].x - 11.5).abs() < 1e-9);
        assert!((loaded.emeralds[0].y - 77.0).abs() < 1e-9);
    }
}
