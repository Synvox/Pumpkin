//! Fetch Hypixel 4v4v4v4 maps from Odsodium/Hypixel-Bedwars-Maps.

#![allow(clippy::print_stdout, clippy::print_stderr)]

use std::io::Write;
use std::path::PathBuf;

use pumpkin_bedwars::fetch::{fetch_maps, write_bundled_configs};

fn main() {
    let dest = std::env::args()
        .nth(1)
        .map_or_else(|| PathBuf::from("bedwars-maps"), PathBuf::from);
    let mut out = std::io::stdout();
    match fetch_maps(&dest) {
        Ok(report) => {
            let _ = writeln!(
                out,
                "extracted {} maps into {}",
                report.extracted.len(),
                report.dest.display()
            );
            for name in report.extracted {
                let _ = writeln!(out, "  {name}");
            }
            let _ = writeln!(out, "wrote {} map.toml files", report.configs.len());
        }
        Err(err) => {
            let _ = writeln!(out, "download failed ({err}); writing bundled configs");
            match write_bundled_configs(&dest) {
                Ok(names) => {
                    let _ = writeln!(
                        out,
                        "wrote {} bundled configs to {}",
                        names.len(),
                        dest.display()
                    );
                }
                Err(write_err) => {
                    let _ = writeln!(out, "bundled write failed: {write_err}");
                    std::process::exit(1);
                }
            }
        }
    }
}
