//! Runs the Sails director-app Node suite as part of `cargo test -p pumpkin-kingdoms`.

#![allow(
    clippy::expect_used,
    clippy::print_stderr,
    clippy::unwrap_used,
    clippy::useless_conversion
)]

use std::path::PathBuf;
use std::process::Command;

fn app_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("director-app")
}

fn run_node(args: &[&str]) -> (i32, String) {
    let out = Command::new("node")
        .args(args)
        .current_dir(app_dir())
        .output()
        .expect("node must be installed to test director-app");
    let mut text = String::new();
    text.push_str(&String::from_utf8_lossy(&out.stdout));
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.code().unwrap_or(1), text)
}

#[test]
fn director_app_unit_tests() {
    let (code, text) = run_node(&[
        "--test",
        "test/hmac.test.js",
        "test/replay.test.js",
        "test/strategy.test.js",
        "test/backoff.test.js",
        "test/loop.test.js",
        "test/map-view.test.js",
    ]);
    eprintln!("{text}");
    assert_eq!(code, 0, "director-app node tests failed:\n{text}");
}

/// Boots a real pumpkin server. Nextest/CI skip this; run with `--ignored`
/// (or `node crates/kingdoms/director-app/scripts/live-e2e.js`) for artifacts.
#[test]
#[ignore = "boots a real pumpkin server; run with --ignored"]
fn director_app_live_e2e() {
    let artifact =
        std::env::var("ARTIFACT_DIR").unwrap_or_else(|_| "/opt/cursor/artifacts".to_owned());
    let _ = std::fs::create_dir_all(&artifact);
    let out = Command::new("node")
        .arg("scripts/live-e2e.js")
        .current_dir(app_dir())
        .env("ARTIFACT_DIR", &artifact)
        .env("KINGDOMS_E2E_MS", "360000")
        .output()
        .expect("node live-e2e");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    eprintln!("{text}");
    assert!(
        out.status.success(),
        "director-app live e2e failed:\n{text}"
    );
}
