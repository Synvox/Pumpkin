//! Hypixel-faithful 4v4v4v4 Bedwars minigame.
//!
//! Gameplay lives here so upstream Pumpkin files stay limited to the small
//! opt-in hook in `crates/pumpkin`. Kingdoms is left untouched.

#![cfg_attr(
    test,
    allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::print_stderr
    )
)]
#![allow(
    clippy::assigning_clones,
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::doc_markdown,
    clippy::explicit_auto_deref,
    clippy::field_reassign_with_default,
    clippy::items_after_test_module,
    clippy::manual_is_multiple_of,
    clippy::manual_is_variant_and,
    clippy::map_unwrap_or,
    clippy::match_same_arms,
    clippy::missing_const_for_fn,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions,
    clippy::must_use_candidate,
    clippy::needless_borrow,
    clippy::needless_pass_by_value,
    clippy::needless_range_loop,
    clippy::needless_return,
    clippy::semicolon_outside_block,
    clippy::similar_names,
    clippy::single_char_pattern,
    clippy::too_many_arguments,
    clippy::too_many_lines,
    clippy::trivially_copy_pass_by_ref,
    clippy::type_complexity
)]

use std::sync::Arc;

use pumpkin_core::plugin::{
    EventHandler, EventPriority, Payload, PluginFuture, TypedEventHandler, world::WorldInitEvent,
};
use pumpkin_core::server::Server;
use tracing::info;

pub mod ai;
pub mod anvil;
pub mod arena;
pub mod catalog;
pub mod combat;
pub mod command;
pub mod config;
pub mod discover;
pub mod edit;
pub mod events;
pub mod fetch;
pub mod game;
pub mod generators;
pub mod gui;
pub mod hologram;
pub mod inventory;
pub mod legacy;
pub mod live_world;
pub mod map;
pub mod npc;
pub mod player;
pub mod presence;
pub mod runtime;
pub mod shop;
pub mod sim;
pub mod team;
pub mod timeline;
pub mod traps;
pub mod upgrades;

pub use config::{BedwarsConfig, BotDifficulty, BotFillMode};
pub use game::{MatchPhase, MatchSnapshot};
pub use map::{BundledMap, MapConfig};
pub use team::TeamColor;

/// Default Java port when Bedwars mode is enabled and the config still uses 25565.
pub const DEFAULT_PORT: u16 = 25566;

/// Default 4v4v4v4 map (Eastwood: open forge pits and clear shop flanks).
pub const DEFAULT_MAP: &str = "eastwood";

/// GitHub archive used by `bedwars-fetch-maps`.
pub const MAPS_ARCHIVE_URL: &str =
    "https://github.com/Odsodium/Hypixel-Bedwars-Maps/archive/refs/heads/main.zip";

/// Folder inside the archive that holds 4v4v4v4 (and 3v3v3v3) maps.
pub const MAPS_ARCHIVE_FOLDER: &str = "4v4v4v4 and 3v3v3v3";

/// Applies Bedwars CLI/env overrides to Pumpkin config before the server binds.
///
/// Returns whether Bedwars mode should be installed after `PumpkinServer::new`.
pub fn prepare_server_config(
    args: impl Iterator<Item = String>,
    config: &mut pumpkin_config::PumpkinConfig,
) -> bool {
    let cfg = BedwarsConfig::load_with_args(args);
    if !cfg.enabled {
        return false;
    }
    let java = &mut config.advanced.networking.java;
    if java.address.port() == 25565 {
        java.address.set_port(cfg.port);
    }
    java.max_players = java.max_players.max(16);
    java.online_mode = false;
    java.encryption = false;
    java.motd = format!("Pumpkin Bedwars 4v4v4v4 \u{00b7} {}", cfg.map);
    config.basic.allow_nether = false;
    config.basic.allow_end = false;
    config.basic.spawn_protection = 0;
    config.basic.force_gamemode = true;
    config.advanced.pvp.enabled = true;
    config.advanced.pvp.knockback = true;
    let maps = cfg.maps_path();
    let (map, _) = map::resolve_map(&cfg.map, &maps);
    live_world::prepare_world_folder(&config.basic.get_world_path(), config.basic.seed, map.lobby);
    true
}

/// Installs Bedwars commands, events, and the match director.
pub fn install(server: &Server) {
    install_with_config(server, BedwarsConfig::load());
}

/// Install Bedwars with an explicit config (tests boot a server without CLI flags).
pub fn install_with_config(server: &Server, cfg: BedwarsConfig) {
    pumpkin_core::server::KINGDOMS_TICK_WORLDS_INLINE
        .store(true, std::sync::atomic::Ordering::Relaxed);
    runtime::lock().configure(cfg.clone());
    server.command_dispatcher.rcu(|dispatcher| {
        let mut next = (**dispatcher).clone();
        command::register(&mut next, &server.permission_manager);
        Arc::new(next)
    });
    events::register(server);
    register_world_init_handler(server);
    let lobby = runtime::lock().r#match.as_ref().map(|m| m.map.lobby);
    if let Some(lobby) = lobby {
        server.level_info.rcu(|current| {
            let mut next = (**current).clone();
            next.spawn_x = lobby.x.floor() as i32;
            next.spawn_y = lobby.y.floor() as i32;
            next.spawn_z = lobby.z.floor() as i32;
            Arc::new(next)
        });
    }
    for world in server.worlds.load().iter() {
        runtime::lock().attach_world(world);
    }
    info!(
        map = %cfg.map,
        port = cfg.port,
        "Bedwars 4v4v4v4 installed"
    );
}

fn register_world_init_handler(server: &Server) {
    let handler = Arc::new(TypedEventHandler {
        handler: Arc::new(AttachOnWorldInit),
        priority: EventPriority::Normal,
        blocking: true,
        source: Some("bedwars".to_string()),
        _phantom: std::marker::PhantomData,
    });
    server.plugin_manager.handlers.rcu(|handlers| {
        let mut next = (**handlers).clone();
        next.entry(WorldInitEvent::get_name_static())
            .or_default()
            .push(handler.clone());
        Arc::new(next)
    });
}

struct AttachOnWorldInit;

impl EventHandler<WorldInitEvent> for AttachOnWorldInit {
    fn handle<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a WorldInitEvent,
    ) -> PluginFuture<'a, ()> {
        runtime::lock().attach_world(&event.world);
        Box::pin(async {})
    }

    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut WorldInitEvent,
    ) -> PluginFuture<'a, ()> {
        runtime::lock().attach_world(&event.world);
        Box::pin(async {})
    }
}

/// True when `--bedwars` / `PUMPKIN_BEDWARS=1` / `bedwars.toml` enabled Bedwars.
#[must_use]
pub fn is_requested(args: impl Iterator<Item = String>) -> bool {
    BedwarsConfig::load_with_args(args).enabled
}

#[cfg(test)]
mod live_protocol;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_port_is_25566() {
        assert_eq!(DEFAULT_PORT, 25566);
    }
}
