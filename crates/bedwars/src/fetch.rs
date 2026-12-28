//! Download and prepare maps from `Odsodium/Hypixel-Bedwars-Maps`.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use zip::ZipArchive;

use crate::map::{BUNDLED, MapConfig, classic_layout};
use crate::{MAPS_ARCHIVE_FOLDER, MAPS_ARCHIVE_URL};

const ICONIC: [&str; 7] = [
    "Dreamgrove",
    "Eastwood",
    "Lectus",
    "Aquarium",
    "Carapace",
    "Catalyst",
    "Invasion",
];

#[derive(Debug, Clone)]
pub struct FetchReport {
    pub dest: PathBuf,
    pub extracted: Vec<String>,
    pub configs: Vec<String>,
}

/// Fetch the GitHub archive and write `map.toml` beside each 4v4v4v4 world.
pub fn fetch_maps(dest: &Path) -> Result<FetchReport, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let bytes = download(MAPS_ARCHIVE_URL)?;
    let extracted = extract_maps(&bytes, dest)?;
    let mut configs = Vec::new();
    let iconic: Vec<String> = ICONIC.iter().map(|s| (*s).to_string()).collect();
    for name in extracted.iter().chain(iconic.iter()) {
        let dir = dest.join(name.to_ascii_lowercase());
        if !dir.exists() {
            continue;
        }
        let cfg_path = dir.join("map.toml");
        if !cfg_path.exists() {
            let cfg = MapConfig::bundled(name)
                .or_else(|| MapConfig::bundled(&name.to_ascii_lowercase()))
                .unwrap_or_else(|| classic_layout(name, 72.0, 75.0));
            let text = toml::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
            fs::write(&cfg_path, text).map_err(|e| e.to_string())?;
            configs.push(name.clone());
        }
    }
    for bundled in BUNDLED {
        let dir = dest.join(bundled);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let cfg_path = dir.join("map.toml");
        if !cfg_path.exists()
            && let Some(cfg) = MapConfig::bundled(bundled)
        {
            let text = toml::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
            fs::write(cfg_path, text).map_err(|e| e.to_string())?;
            configs.push(bundled.to_string());
        }
    }
    Ok(FetchReport {
        dest: dest.to_path_buf(),
        extracted,
        configs,
    })
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    rt.block_on(async {
        let client = reqwest::Client::builder()
            .user_agent("pumpkin-bedwars")
            .build()
            .map_err(|e| e.to_string())?;
        let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            return Err(format!("download failed: {}", resp.status()));
        }
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| e.to_string())
    })
}

fn extract_maps(bytes: &[u8], dest: &Path) -> Result<Vec<String>, String> {
    let reader = io::Cursor::new(bytes);
    let mut zip = ZipArchive::new(reader).map_err(|e| e.to_string())?;
    let mut names = Vec::new();
    for i in 0..zip.len() {
        let mut file = zip.by_index(i).map_err(|e| e.to_string())?;
        let Some(name) = file.enclosed_name() else {
            continue;
        };
        let name = name.to_string_lossy().replace('\\', "/");
        let Some(rel) = strip_maps_prefix(&name) else {
            continue;
        };
        if rel.is_empty() {
            continue;
        }
        let map_name = rel.split('/').next().unwrap_or(rel);
        if !names.iter().any(|n| n == map_name) {
            names.push(map_name.to_string());
        }
        let out = dest
            .join(map_name.to_ascii_lowercase())
            .join(rel_after_map(rel));
        if file.is_dir() || name.ends_with('/') {
            fs::create_dir_all(&out).map_err(|e| e.to_string())?;
            continue;
        }
        if let Some(parent) = out.parent() {
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let mut dest_file = File::create(&out).map_err(|e| e.to_string())?;
        io::copy(&mut file, &mut dest_file).map_err(|e| e.to_string())?;
        dest_file.flush().map_err(|e| e.to_string())?;
    }
    Ok(names)
}

fn strip_maps_prefix(path: &str) -> Option<&str> {
    let lower = path.to_ascii_lowercase();
    let needle = MAPS_ARCHIVE_FOLDER.to_ascii_lowercase();
    let idx = lower.find(&needle)?;
    let rest = &path[idx + MAPS_ARCHIVE_FOLDER.len()..];
    Some(rest.trim_start_matches('/'))
}

fn rel_after_map(rel: &str) -> String {
    rel.split_once('/')
        .map(|(_, rest)| rest.to_string())
        .unwrap_or_default()
}

/// Prepare bundled configs without hitting the network.
pub fn write_bundled_configs(dest: &Path) -> Result<Vec<String>, String> {
    fs::create_dir_all(dest).map_err(|e| e.to_string())?;
    let mut written = Vec::new();
    for name in BUNDLED {
        let dir = dest.join(name);
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        if let Some(cfg) = MapConfig::bundled(name) {
            fs::write(
                dir.join("map.toml"),
                toml::to_string_pretty(&cfg).map_err(|e| e.to_string())?,
            )
            .map_err(|e| e.to_string())?;
            written.push(name.to_string());
        }
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_configs_offline() {
        let dir = std::env::temp_dir().join(format!("bw-maps-{}", std::process::id()));
        let names = write_bundled_configs(&dir).unwrap();
        assert!(names.contains(&"dreamgrove".to_string()));
        assert!(dir.join("eastwood/map.toml").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn strip_prefix() {
        let p = "Hypixel-Bedwars-Maps-main/4v4v4v4 and 3v3v3v3/Dreamgrove/region/r.0.0.mca";
        assert_eq!(strip_maps_prefix(p), Some("Dreamgrove/region/r.0.0.mca"));
    }
}
