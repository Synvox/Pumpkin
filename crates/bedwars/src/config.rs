//! `bedwars.toml` plus CLI / env overrides.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::DEFAULT_PORT;

const FILE: &str = "bedwars.toml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BotDifficulty {
    Easy,
    #[default]
    Normal,
    Hard,
}

impl BotDifficulty {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "easy" => Some(Self::Easy),
            "normal" | "medium" => Some(Self::Normal),
            "hard" => Some(Self::Hard),
            _ => None,
        }
    }

    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Easy => "easy",
            Self::Normal => "normal",
            Self::Hard => "hard",
        }
    }

    /// Reaction delay in ticks.
    #[must_use]
    pub const fn reaction(self) -> u32 {
        match self {
            Self::Easy => 8,
            Self::Normal => 4,
            Self::Hard => 1,
        }
    }

    /// Ground walk/sprint step per tick (4.3–5.6 blocks/sec).
    #[must_use]
    pub const fn walk_speed(self) -> f64 {
        match self {
            Self::Easy => 0.215,
            Self::Normal => 0.25,
            Self::Hard => 0.28,
        }
    }

    /// Shift-bridge step per tick (~1.2 / 1.7 / 2.4 blocks/sec).
    #[must_use]
    pub const fn bridge_speed(self) -> f64 {
        match self {
            Self::Easy => 0.06,
            Self::Normal => 0.085,
            Self::Hard => 0.12,
        }
    }

    /// Chance per placed bridge block to un-crouch and slip into the void.
    #[must_use]
    pub const fn bridge_slip(self) -> f32 {
        match self {
            Self::Easy => 0.015,
            Self::Normal => 0.01,
            Self::Hard => 0.004,
        }
    }

    #[must_use]
    pub const fn melee_range(self) -> f64 {
        match self {
            Self::Easy => 2.6,
            Self::Normal => 3.1,
            Self::Hard => 3.4,
        }
    }

    #[must_use]
    pub const fn hit_chance(self) -> f32 {
        match self {
            Self::Easy => 0.45,
            Self::Normal => 0.72,
            Self::Hard => 0.92,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BotFillMode {
    #[default]
    Fill,
    Count,
    Off,
}

impl BotFillMode {
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "fill" | "auto" => Some(Self::Fill),
            "count" => Some(Self::Count),
            "off" | "none" | "0" => Some(Self::Off),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BedwarsConfig {
    pub enabled: bool,
    pub port: u16,
    pub map: String,
    pub maps_dir: String,
    pub auto_fill_bots: bool,
    pub bot_count: u8,
    pub bot_difficulty: BotDifficulty,
    pub bot_fill: BotFillMode,
    pub fast_iron: bool,
}

impl Default for BedwarsConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            map: crate::DEFAULT_MAP.to_string(),
            maps_dir: "bedwars-maps".to_string(),
            auto_fill_bots: true,
            bot_count: 16,
            bot_difficulty: BotDifficulty::Normal,
            bot_fill: BotFillMode::Fill,
            fast_iron: true,
        }
    }
}

impl BedwarsConfig {
    #[must_use]
    pub fn load() -> Self {
        Self::load_from_dir(Path::new("."))
    }

    #[must_use]
    pub fn load_with_args(args: impl Iterator<Item = String>) -> Self {
        let mut cfg = Self::load();
        apply_env(&mut cfg);
        apply_args(&mut cfg, args);
        cfg
    }

    #[must_use]
    pub fn load_from_dir(dir: &Path) -> Self {
        let path = dir.join(FILE);
        let mut cfg = std::fs::read_to_string(&path)
            .ok()
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default();
        apply_env(&mut cfg);
        cfg
    }

    #[must_use]
    pub fn maps_path(&self) -> PathBuf {
        PathBuf::from(&self.maps_dir)
    }
}

fn apply_env(cfg: &mut BedwarsConfig) {
    if env_flag("PUMPKIN_BEDWARS") {
        cfg.enabled = true;
    }
    if let Ok(port) = std::env::var("PUMPKIN_BEDWARS_PORT")
        && let Ok(port) = port.parse()
    {
        cfg.port = port;
    }
    if let Ok(map) = std::env::var("PUMPKIN_BEDWARS_MAP")
        && !map.is_empty()
    {
        cfg.map = map;
    }
}

fn env_flag(name: &str) -> bool {
    std::env::var(name)
        .ok()
        .is_some_and(|v| matches!(v.as_str(), "1" | "true" | "TRUE" | "yes" | "on"))
}

fn apply_args(cfg: &mut BedwarsConfig, args: impl Iterator<Item = String>) {
    let args: Vec<String> = args.collect();
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        if arg == "--bedwars" {
            cfg.enabled = true;
        } else if let Some(port) = arg.strip_prefix("--bedwars-port=") {
            if let Ok(port) = port.parse() {
                cfg.port = port;
                cfg.enabled = true;
            }
        } else if arg == "--bedwars-port" {
            if let Some(port) = args.get(i + 1).and_then(|s| s.parse().ok()) {
                cfg.port = port;
                cfg.enabled = true;
                i += 1;
            }
        } else if let Some(map) = arg.strip_prefix("--bedwars-map=") {
            cfg.map = map.to_string();
            cfg.enabled = true;
        } else if arg == "--bedwars-map"
            && let Some(map) = args.get(i + 1)
        {
            cfg.map = map.clone();
            cfg.enabled = true;
            i += 1;
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cli_enables_and_sets_port() {
        let cfg = BedwarsConfig::load_with_args(
            [
                "--bedwars",
                "--bedwars-port",
                "25566",
                "--bedwars-map",
                "eastwood",
            ]
            .into_iter()
            .map(str::to_string),
        );
        assert!(cfg.enabled);
        assert_eq!(cfg.port, 25566);
        assert_eq!(cfg.map, "eastwood");
    }
}
