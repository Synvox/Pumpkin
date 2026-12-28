//! Live Java 26.3 (protocol 777) TCP client against a real Bedwars Pumpkin server.
//!
//! Confirms every `SynchronizePlayerPosition` in order, the way vanilla 26.3 does.

use std::collections::{HashMap, HashSet};
use std::io::Cursor;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use bytes::Bytes;
use pumpkin_config::{AdvancedConfiguration, BasicConfiguration, TelemetryConfig};
use pumpkin_core::data::VanillaData;
use pumpkin_core::net::PacketRateLimiter;
use pumpkin_core::net::java::pending::PendingConnection;
use pumpkin_core::plugin::api::events::server::ServerTickEndEvent;
use pumpkin_core::plugin::api::events::server::ServerTickStartEvent;
use pumpkin_core::serve_java_connection;
use pumpkin_core::server::Server;
use pumpkin_data::entity::EntityType;
use pumpkin_data::item::Item;
use pumpkin_data::item_stack::ItemStack;
use pumpkin_data::packet::CURRENT_MC_VERSION;
use pumpkin_data::{Block, BlockState};
use pumpkin_protocol::codec::item_stack_seralizer::OptionalItemStackHash;
use pumpkin_protocol::codec::var_int::VarInt;
use pumpkin_protocol::java::client::config::{CConfigPing, CFinishConfig, CKnownPacks};
use pumpkin_protocol::java::client::login::CLoginSuccess;
use pumpkin_protocol::java::client::play::{
    CBlockUpdate, CChunkBatchEnd, CChunkData, CDisplayObjective, CEntityPositionSync, CHeadRot,
    CKeepAlive, CLogin, COpenScreen, CPlayDisconnect, CPlayerInfoUpdate, CPlayerPosition,
    CSetEquipment, CSetHealth, CSpawnEntity, CSwingArm, CUpdateEntityPos, CUpdateScore,
};
use pumpkin_protocol::java::packet_decoder::TCPNetworkDecoder;
use pumpkin_protocol::java::packet_encoder::TCPNetworkEncoder;
use pumpkin_protocol::java::server::config::{
    SAcknowledgeFinishConfig, SClientInformationConfig, SConfigPong, SKnownPacks,
};
use pumpkin_protocol::java::server::handshake::SHandShake;
use pumpkin_protocol::java::server::login::{SLoginAcknowledged, SLoginStart};
use pumpkin_protocol::java::server::play::{
    SChatCommand, SChunkBatch, SClickSlot, SClientTickEnd, SConfirmTeleport, SKeepAlive,
    SPlayerLoaded, SPlayerPosition, SlotActionType,
};
use pumpkin_protocol::packet::MultiVersionJavaPacket;
use pumpkin_protocol::ser::{NetworkReadExt, NetworkWriteExt};
use pumpkin_protocol::{ClientPacket, ConnectionState, RawPacket, ServerPacket};
use pumpkin_util::GameMode;
use pumpkin_util::PermissionLvl;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::math::vector2::Vector2;
use pumpkin_util::math::vector3::Vector3;
use pumpkin_util::version::JavaMinecraftVersion;
use tokio::io::{BufReader, BufWriter};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;
use tokio::time::{sleep, timeout};
use uuid::Uuid;

use crate::config::{BedwarsConfig, BotDifficulty, BotFillMode};
use crate::game::MatchPhase;
use crate::install_with_config;
use crate::live_world;
use crate::map;
use crate::runtime;

const PACKET_TIMEOUT: Duration = Duration::from_secs(60);
const NAME: &str = "SynvoxE2E";
/// Vanilla Java PLAYER tracking range (8 chunks). Annotated Eastwood puts Blue
/// 134 blocks from Red, so a player on Red cannot see Blue's 4 bots.
const ENTITY_TRACKING_RANGE: f64 = 128.0;

static E2E_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct WireStats {
    teleports: Vec<(i32, Vector3<f64>)>,
    chunks: Vec<(i32, i32)>,
    player_spawns: u32,
    player_visible: HashSet<i32>,
    player_spawn_pos: HashMap<i32, Vector3<f64>>,
    player_last_pos: HashMap<i32, Vector3<f64>>,
    removed_entity_ids: HashSet<i32>,
    villager_spawns: u32,
    item_spawns: u32,
    spawn_ok: u32,
    spawn_fail: u32,
    spawn_types: Vec<i32>,
    player_info: u32,
    entity_moves: u32,
    block_updates: u32,
    wooden_sword: bool,
    leather_armor: u32,
    scoreboard: bool,
    score_names: HashSet<String>,
    min_health: f32,
    min_food: i32,
    last_food: i32,
    open_screens: u32,
    last_sync_id: i32,
    head_rots: u32,
    swings: u32,
    villager_pos: Vec<(i32, Vector3<f64>)>,
    max_villager_drift: f64,
    disconnects: Vec<String>,
    loaded_sent: bool,
    batch_ends: u32,
    packet_ids: [u32; 128],
}

impl WireStats {
    fn new() -> Self {
        Self {
            teleports: Vec::new(),
            chunks: Vec::new(),
            player_spawns: 0,
            player_visible: HashSet::new(),
            player_spawn_pos: HashMap::new(),
            player_last_pos: HashMap::new(),
            removed_entity_ids: HashSet::new(),
            villager_spawns: 0,
            item_spawns: 0,
            spawn_ok: 0,
            spawn_fail: 0,
            spawn_types: Vec::new(),
            player_info: 0,
            entity_moves: 0,
            block_updates: 0,
            wooden_sword: false,
            leather_armor: 0,
            scoreboard: false,
            score_names: HashSet::new(),
            min_health: 20.0,
            min_food: 20,
            last_food: 20,
            open_screens: 0,
            last_sync_id: 0,
            head_rots: 0,
            swings: 0,
            villager_pos: Vec::new(),
            max_villager_drift: 0.0,
            disconnects: Vec::new(),
            loaded_sent: false,
            batch_ends: 0,
            packet_ids: [0; 128],
        }
    }
}

struct LiveClient {
    writer: TCPNetworkEncoder<BufWriter<tokio::net::tcp::OwnedWriteHalf>>,
    rx: mpsc::UnboundedReceiver<Result<RawPacket, String>>,
    reader_task: tokio::task::JoinHandle<()>,
    position: Vector3<f64>,
    yaw: f32,
    pitch: f32,
    stats: WireStats,
}

impl Drop for LiveClient {
    fn drop(&mut self) {
        self.reader_task.abort();
    }
}

impl LiveClient {
    async fn send_packet<P: ClientPacket + MultiVersionJavaPacket>(
        &mut self,
        packet: &P,
    ) -> Result<(), String> {
        send_framed(&mut self.writer, packet).await
    }

    async fn recv(&mut self) -> Result<RawPacket, String> {
        match timeout(PACKET_TIMEOUT, self.rx.recv()).await {
            Ok(Some(Ok(packet))) => Ok(packet),
            Ok(Some(Err(err))) => Err(err),
            Ok(None) => Err("live client reader closed".to_string()),
            Err(_) => Err("timed out waiting for a Java 26.3 packet".to_string()),
        }
    }

    async fn handle_play(&mut self, pkt: RawPacket) -> Result<(), String> {
        let version = CURRENT_MC_VERSION;
        let pos_id = CPlayerPosition::to_id(version);
        let keep_id = CKeepAlive::to_id(version);
        let batch_id = CChunkBatchEnd::to_id(version);
        let chunk_id = CChunkData::to_id(version);
        let spawn_id = CSpawnEntity::to_id(version);
        let remove_id = pumpkin_data::packet::clientbound::play::REMOVE_ENTITIES.to_id(version);
        let info_id = CPlayerInfoUpdate::to_id(version);
        let equip_id = CSetEquipment::to_id(version);
        let health_id = CSetHealth::to_id(version);
        let score_id = CUpdateScore::to_id(version);
        let display_id = CDisplayObjective::to_id(version);
        let sync_id = CEntityPositionSync::to_id(version);
        let rel_id = CUpdateEntityPos::to_id(version);
        let block_id = CBlockUpdate::to_id(version);
        let kick_id = CPlayDisconnect::to_id(version);
        let inv_id = pumpkin_data::packet::clientbound::play::SET_PLAYER_INVENTORY.to_id(version);
        let open_id = COpenScreen::to_id(version);
        let head_id = CHeadRot::to_id(version);
        let swing_id = CSwingArm::to_id(version);

        if (0..128).contains(&pkt.id) {
            self.stats.packet_ids[pkt.id as usize] += 1;
        }
        if pkt.id == kick_id {
            let reason = String::from_utf8_lossy(&pkt.payload).into_owned();
            self.stats.disconnects.push(reason.clone());
            return Err(format!("play disconnect: {reason}"));
        }
        if pkt.id == keep_id {
            let mut slice = &pkt.payload[..];
            let keep = CKeepAlive::read(&mut slice, &version)
                .map_err(|err| format!("CKeepAlive: {err}"))?;
            self.send_packet(&SKeepAlive {
                keep_alive_id: keep.keep_alive_id,
            })
            .await?;
            return Ok(());
        }
        if pkt.id == batch_id {
            self.stats.batch_ends += 1;
            self.send_packet(&SChunkBatch {
                chunks_per_tick: 80.0,
            })
            .await?;
            return Ok(());
        }
        if pkt.id == pos_id {
            let mut slice = &pkt.payload[..];
            let pos = CPlayerPosition::read(&mut slice, &version)
                .map_err(|err| format!("CPlayerPosition: {err}"))?;
            self.position = pos.position;
            self.yaw = pos.yaw;
            self.pitch = pos.pitch;
            self.stats.teleports.push((pos.teleport_id.0, pos.position));
            self.send_packet(&SConfirmTeleport {
                teleport_id: pos.teleport_id,
                position: pos.position,
                yaw: pos.yaw,
                pitch: pos.pitch,
            })
            .await?;
            self.send_packet(&SPlayerPosition {
                position: pos.position,
                collision: 1,
            })
            .await?;
            if !self.stats.loaded_sent {
                self.send_packet(&SPlayerLoaded).await?;
                self.stats.loaded_sent = true;
            }
            return Ok(());
        }
        if pkt.id == chunk_id && pkt.payload.len() >= 8 {
            let mut slice = &pkt.payload[..];
            let x = slice
                .get_i32_be()
                .map_err(|err| format!("chunk x: {err}"))?;
            let z = slice
                .get_i32_be()
                .map_err(|err| format!("chunk z: {err}"))?;
            self.stats.chunks.push((x, z));
            return Ok(());
        }
        if pkt.id == spawn_id {
            match CSpawnEntity::read_packet_data(Cursor::new(&pkt.payload[..]), &version) {
                Ok(spawn) => {
                    self.stats.spawn_ok += 1;
                    let ty = spawn.r#type.0;
                    if self.stats.spawn_types.len() < 32 {
                        self.stats.spawn_types.push(ty);
                    }
                    if ty == i32::from(EntityType::PLAYER.id) {
                        self.stats.player_spawns += 1;
                        self.stats.player_visible.insert(spawn.entity_id.0);
                        self.stats
                            .player_spawn_pos
                            .insert(spawn.entity_id.0, spawn.position);
                        self.stats
                            .player_last_pos
                            .insert(spawn.entity_id.0, spawn.position);
                    } else if ty == i32::from(EntityType::VILLAGER.id) {
                        self.stats.villager_spawns += 1;
                        self.stats
                            .villager_pos
                            .push((spawn.entity_id.0, spawn.position));
                    } else if ty == i32::from(EntityType::ITEM.id) {
                        self.stats.item_spawns += 1;
                    }
                }
                Err(_) => self.stats.spawn_fail += 1,
            }
            return Ok(());
        }
        if pkt.id == remove_id {
            let mut slice = &pkt.payload[..];
            if let Ok(count) = slice.get_var_int() {
                for _ in 0..count.0.max(0) {
                    if let Ok(id) = slice.get_var_int() {
                        self.stats.removed_entity_ids.insert(id.0);
                        self.stats.player_visible.remove(&id.0);
                    }
                }
            }
            return Ok(());
        }
        if pkt.id == info_id {
            self.stats.player_info += 1;
            return Ok(());
        }
        if pkt.id == equip_id {
            let mut slice = &pkt.payload[..];
            if let Ok(eq) = CSetEquipment::read(&mut slice, &version) {
                for (_slot, stack) in &eq.equipment {
                    let name = stack.0.as_ref().item.registry_key;
                    if name == "wooden_sword" {
                        self.stats.wooden_sword = true;
                    }
                    if name.starts_with("leather_") {
                        self.stats.leather_armor += 1;
                    }
                }
            }
            return Ok(());
        }
        if pkt.id == inv_id {
            let mut slice = &pkt.payload[..];
            if let (Ok(_slot), Ok(count)) = (slice.get_var_int(), slice.get_var_int())
                && count.0 > 0
                && let Ok(id) = slice.get_var_int()
            {
                if id.0 == i32::from(Item::WOODEN_SWORD.id) {
                    self.stats.wooden_sword = true;
                }
                if id.0 == i32::from(Item::LEATHER_HELMET.id)
                    || id.0 == i32::from(Item::LEATHER_CHESTPLATE.id)
                    || id.0 == i32::from(Item::LEATHER_LEGGINGS.id)
                    || id.0 == i32::from(Item::LEATHER_BOOTS.id)
                {
                    self.stats.leather_armor += 1;
                }
            }
            return Ok(());
        }
        if pkt.id == health_id {
            let mut slice = &pkt.payload[..];
            if let Ok(health) = CSetHealth::read(&mut slice, &version) {
                self.stats.min_health = self.stats.min_health.min(health.health);
                self.stats.last_food = health.food.0;
                self.stats.min_food = self.stats.min_food.min(health.food.0);
            }
            return Ok(());
        }
        if pkt.id == open_id {
            self.stats.open_screens += 1;
            let mut slice = &pkt.payload[..];
            if let Ok(sync) = slice.get_var_int() {
                self.stats.last_sync_id = sync.0;
            }
            return Ok(());
        }
        if pkt.id == head_id {
            self.stats.head_rots += 1;
            return Ok(());
        }
        if pkt.id == swing_id {
            self.stats.swings += 1;
            return Ok(());
        }
        if pkt.id == score_id {
            self.stats.scoreboard = true;
            let mut slice = &pkt.payload[..];
            if let Ok(name) = slice.get_str() {
                self.stats.score_names.insert(name.to_string());
            }
            return Ok(());
        }
        if pkt.id == display_id {
            self.stats.scoreboard = true;
            return Ok(());
        }
        if pkt.id == sync_id {
            self.stats.entity_moves += 1;
            let mut slice = &pkt.payload[..];
            if let Ok(id) = slice.get_var_int()
                && slice.get_var_int().is_ok()
                && let (Ok(x), Ok(y), Ok(z)) =
                    (slice.get_f64_be(), slice.get_f64_be(), slice.get_f64_be())
            {
                let pos = Vector3::new(x, y, z);
                if self.stats.player_spawn_pos.contains_key(&id.0) {
                    self.stats.player_last_pos.insert(id.0, pos);
                }
                for (vid, origin) in &self.stats.villager_pos {
                    if *vid == id.0 {
                        let d = (x - origin.x)
                            .abs()
                            .max((y - origin.y).abs())
                            .max((z - origin.z).abs());
                        self.stats.max_villager_drift = self.stats.max_villager_drift.max(d);
                    }
                }
            }
            return Ok(());
        }
        if pkt.id == rel_id {
            self.stats.entity_moves += 1;
            return Ok(());
        }
        if pkt.id == block_id {
            self.stats.block_updates += 1;
        }
        Ok(())
    }

    async fn pump_while<F>(
        &mut self,
        server: &Arc<Server>,
        deadline: Duration,
        mut ready: F,
    ) -> Result<(), String>
    where
        F: FnMut(&Self) -> bool,
    {
        let start = Instant::now();
        while start.elapsed() < deadline {
            if ready(self) {
                return Ok(());
            }
            // Drain a large snapshot, then tick. Eastwood floods chunks, so a
            // 48-packet cap can miss the island respawn; an uncapped drain never
            // returns while the live server keeps enqueueing.
            let mut drained = 0;
            while drained < 512 && start.elapsed() < deadline {
                match self.rx.try_recv() {
                    Ok(Ok(pkt)) => {
                        self.handle_play(pkt).await?;
                        drained += 1;
                        // Void death queues an island respawn on the same tick.
                        // Check after every packet so the low-y teleport is not
                        // overwritten before `ready` runs.
                        if ready(self) {
                            return Ok(());
                        }
                    }
                    Ok(Err(err)) => return Err(err),
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => {
                        return Err("live client reader closed".to_string());
                    }
                }
            }
            self.send_packet(&SClientTickEnd).await?;
            live_tick(server);
            if drained == 0 {
                match timeout(Duration::from_millis(20), self.rx.recv()).await {
                    Ok(Some(Ok(pkt))) => {
                        self.handle_play(pkt).await?;
                        if ready(self) {
                            return Ok(());
                        }
                    }
                    Ok(Some(Err(err))) => return Err(err),
                    Ok(None) => return Err("live client reader closed".to_string()),
                    Err(_) => {}
                }
            }
        }
        if ready(self) {
            Ok(())
        } else {
            Err("timed out waiting for live-protocol condition".to_string())
        }
    }
}

async fn send_framed<P: ClientPacket + MultiVersionJavaPacket>(
    writer: &mut TCPNetworkEncoder<BufWriter<tokio::net::tcp::OwnedWriteHalf>>,
    packet: &P,
) -> Result<(), String> {
    let packet_id = P::to_id(CURRENT_MC_VERSION);
    let mut buf = Vec::new();
    buf.write_var_int(&VarInt(packet_id))
        .map_err(|err| format!("packet id {packet_id}: {err:?}"))?;
    packet
        .write_packet_data(&mut buf, &CURRENT_MC_VERSION)
        .map_err(|err| format!("serialize {packet_id}: {err:?}"))?;
    writer
        .write_packet(Bytes::from(buf))
        .await
        .map_err(|err| format!("write {packet_id}: {err}"))?;
    writer
        .flush()
        .await
        .map_err(|err| format!("flush {packet_id}: {err}"))
}

fn live_tick(server: &Arc<Server>) {
    let tick = server.tick_count.load(Ordering::Relaxed);
    server
        .plugin_manager
        .fire_blocking(server, &mut ServerTickStartEvent::new(tick));
    server.tick();
    server
        .plugin_manager
        .fire_blocking(server, &mut ServerTickEndEvent::new(tick, 0));
}

fn maps_dir() -> PathBuf {
    for candidate in [
        PathBuf::from("/tmp/bedwars-maps"),
        PathBuf::from("bedwars-maps"),
        PathBuf::from("crates/bedwars/bedwars-maps"),
    ] {
        if candidate.join("dreamgrove").is_dir() || candidate.join("eastwood").is_dir() {
            return candidate;
        }
    }
    PathBuf::from("bedwars-maps")
}

async fn boot_server() -> Result<(Arc<Server>, SocketAddr, tempfile::TempDir, Vector3<f64>), String>
{
    let temp = tempfile::tempdir().map_err(|err| format!("tempdir: {err}"))?;
    let maps = maps_dir();
    let cfg = BedwarsConfig {
        enabled: true,
        port: 0,
        map: crate::DEFAULT_MAP.to_string(),
        maps_dir: maps.to_string_lossy().into_owned(),
        auto_fill_bots: true,
        bot_count: 16,
        bot_difficulty: BotDifficulty::Normal,
        bot_fill: BotFillMode::Fill,
        fast_iron: true,
    };
    let (map, _) = map::resolve_map(&cfg.map, &maps);
    let lobby = live_world::safe_spawn(
        &{
            let mut arena = map::resolve_map(&cfg.map, &maps).1;
            live_world::ensure_spawn_footing(&mut arena, &map);
            arena
        },
        map.lobby,
    );

    let basic_config = BasicConfiguration {
        default_level_name: temp.path().to_string_lossy().into_owned(),
        allow_nether: false,
        allow_end: false,
        allow_chat_reports: false,
        op_permission_level: PermissionLvl::Four,
        spawn_protection: 0,
        force_gamemode: true,
        ..Default::default()
    };
    live_world::prepare_world_folder(&basic_config.get_world_path(), basic_config.seed, map.lobby);

    let mut advanced_config = AdvancedConfiguration::default();
    advanced_config.networking.java.online_mode = false;
    advanced_config.networking.java.encryption = false;
    advanced_config.networking.java.compression.enabled = false;
    advanced_config.networking.java.keep_alive_time = 600;
    advanced_config.chat.anti_spam.enabled = false;
    advanced_config.networking.bedrock.enabled = false;
    advanced_config.networking.bedrock.online_mode = false;
    advanced_config.networking.bedrock.authentication.enabled = false;
    advanced_config.player_data.save_player_data = false;
    advanced_config.advancement.save_advancements = false;
    advanced_config.update_checker.enabled = false;

    let server = Server::new(
        basic_config,
        advanced_config,
        TelemetryConfig::default(),
        VanillaData::default(),
        Vec::new(),
    )
    .await
    .map_err(|err| format!("Server::new: {err}"))?;

    runtime::lock().reset_for_test();
    install_with_config(&server, cfg);

    let world = server.get_world_from_dimension(&pumpkin_data::dimension::Dimension::OVERWORLD);
    let lobby_chunk = Vector2::new(
        map.lobby.x.floor() as i32 >> 4,
        map.lobby.z.floor() as i32 >> 4,
    );
    world.level.get_or_fetch_chunk(lobby_chunk, |_| ()).await;
    let pad = BlockPos(Vector3::new(
        lobby.x.floor() as i32,
        lobby.y.floor() as i32 - 1,
        lobby.z.floor() as i32,
    ));
    let stamp_deadline = Instant::now() + Duration::from_secs(30);
    while Instant::now() < stamp_deadline {
        if !world.get_block_state(&pad).is_air() {
            break;
        }
        live_tick(&server);
        sleep(Duration::from_millis(50)).await;
        world.level.get_or_fetch_chunk(lobby_chunk, |_| ()).await;
    }
    if world.get_block_state(&pad).is_air() {
        return Err("lobby pad was never stamped into the live world".to_string());
    }
    live_world::fetch_playable_chunks(&world, &map).await;

    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|err| format!("bind: {err}"))?;
    let addr = listener
        .local_addr()
        .map_err(|err| format!("local_addr: {err}"))?;
    let accept_server = server.clone();
    tokio::spawn(async move {
        let mut next_id = 1u64;
        loop {
            let Ok((connection, client_addr)) = listener.accept().await else {
                break;
            };
            let _ = connection.set_nodelay(true);
            let server = accept_server.clone();
            let client_id = next_id;
            next_id += 1;
            tokio::spawn(async move {
                let packet_limiter = PacketRateLimiter::from_config(
                    &server.advanced_config.networking.java.packet_limiter,
                );
                let pending = PendingConnection::new(
                    connection,
                    client_addr,
                    client_id,
                    packet_limiter,
                    Arc::downgrade(&server),
                );
                serve_java_connection(server, pending).await;
            });
        }
    });

    Ok((server, addr, temp, lobby))
}

async fn connect_play(addr: SocketAddr) -> Result<LiveClient, String> {
    connect_play_as(addr, NAME).await
}

async fn connect_play_as(addr: SocketAddr, name: &str) -> Result<LiveClient, String> {
    let stream = TcpStream::connect(addr)
        .await
        .map_err(|err| format!("connect {addr}: {err}"))?;
    let _ = stream.set_nodelay(true);
    let (read_half, write_half) = stream.into_split();
    let writer = TCPNetworkEncoder::new(BufWriter::new(write_half));
    let (tx, rx) = mpsc::unbounded_channel();
    let reader_task = tokio::spawn(async move {
        let mut decoder = TCPNetworkDecoder::new(BufReader::new(read_half));
        loop {
            match decoder.get_raw_packet().await {
                Ok(packet) => {
                    if tx.send(Ok(packet)).is_err() {
                        break;
                    }
                }
                Err(err) => {
                    let _ = tx.send(Err(format!("decode: {err}")));
                    break;
                }
            }
        }
    });

    let mut client = LiveClient {
        writer,
        rx,
        reader_task,
        position: Vector3::new(0.0, 0.0, 0.0),
        yaw: 0.0,
        pitch: 0.0,
        stats: WireStats::new(),
    };

    client
        .send_packet(&SHandShake {
            protocol_version: VarInt(CURRENT_MC_VERSION.protocol_version()),
            server_address: "127.0.0.1".into(),
            server_port: addr.port(),
            next_state: ConnectionState::Login,
        })
        .await?;
    client
        .send_packet(&SLoginStart {
            name: name.into(),
            uuid: Uuid::new_v4(),
        })
        .await?;

    let login_ok = CLoginSuccess::to_id(CURRENT_MC_VERSION);
    loop {
        let pkt = client.recv().await?;
        if pkt.id == login_ok {
            break;
        }
        let text = String::from_utf8_lossy(&pkt.payload);
        if text.contains("disconnect") || text.contains("Disconnect") {
            return Err(format!("login failed: {text}"));
        }
    }
    client.send_packet(&SLoginAcknowledged).await?;
    client
        .send_packet(&SClientInformationConfig {
            locale: "en_us",
            view_distance: 8,
            chat_mode: VarInt(0),
            chat_colors: true,
            skin_parts: 0x7F,
            main_hand: VarInt(1),
            text_filtering: false,
            server_listing: true,
        })
        .await?;

    let known_id = CKnownPacks::to_id(CURRENT_MC_VERSION);
    let finish_id = CFinishConfig::to_id(CURRENT_MC_VERSION);
    let ping_id = CConfigPing::to_id(CURRENT_MC_VERSION);
    loop {
        let pkt = client.recv().await?;
        if pkt.id == ping_id {
            let mut slice = &pkt.payload[..];
            if let Ok(ping) = CConfigPing::read(&mut slice, &CURRENT_MC_VERSION) {
                client.send_packet(&SConfigPong { id: ping.id }).await?;
            }
        } else if pkt.id == known_id {
            client
                .send_packet(&SKnownPacks {
                    known_packs: Vec::new(),
                })
                .await?;
        } else if pkt.id == finish_id {
            client.send_packet(&SAcknowledgeFinishConfig).await?;
            break;
        }
    }

    let play_login = CLogin::to_id(CURRENT_MC_VERSION);
    let mut saw_login = false;
    let deadline = Instant::now() + PACKET_TIMEOUT;
    while Instant::now() < deadline {
        let pkt = client.recv().await?;
        if pkt.id == play_login {
            saw_login = true;
        }
        client.handle_play(pkt).await?;
        if saw_login && client.stats.loaded_sent {
            break;
        }
    }
    if !saw_login {
        return Err("never received play CLogin".to_string());
    }
    if !client.stats.loaded_sent {
        return Err("never received initial SynchronizePlayerPosition".to_string());
    }
    Ok(client)
}

fn near(pos: Vector3<f64>, dest: Vector3<f64>, max: f64) -> bool {
    (pos.x - dest.x).abs() < max && (pos.y - dest.y).abs() < max && (pos.z - dest.z).abs() < max
}

fn xyz_dist(a: Vector3<f64>, x: f64, y: f64, z: f64) -> f64 {
    let dx = a.x - x;
    let dy = a.y - y;
    let dz = a.z - z;
    (dx * dx + dy * dy + dz * dz).sqrt()
}

fn match_has_human() -> bool {
    runtime::lock()
        .r#match
        .as_ref()
        .is_some_and(|m| m.players.iter().any(|p| !p.bot))
}

fn match_phase() -> Option<MatchPhase> {
    runtime::lock().r#match.as_ref().map(|m| m.phase)
}

fn human_island() -> Option<Vector3<f64>> {
    let rt = runtime::lock();
    let m = rt.r#match.as_ref()?;
    let human = m.players.iter().find(|p| !p.bot)?;
    Some(live_world::exact_spawn(m.map.team(human.team).spawn))
}

/// Air, carpet, or any other non-full non-suffocating pad. Annotated Eastwood
/// keeps 1.8 carpet on the team spawn instead of carving it to air.
fn is_passable_standing(state: &BlockState) -> bool {
    state.is_air() || (!state.is_full_cube() && !state.is_suffocating())
}

fn assert_footing(state_below: &BlockState, at_feet: &BlockState, at_head: &BlockState) {
    assert!(
        !state_below.is_air(),
        "expected solid block under the player, found air"
    );
    assert!(
        is_passable_standing(at_feet),
        "expected air or a passable pad at feet, found a solid block"
    );
    assert!(
        is_passable_standing(at_head),
        "expected air at head, found a solid block"
    );
}

fn assert_hunger_full(server: &Server, client: &LiveClient, phase: &str) {
    assert!(
        client.stats.min_food >= 20,
        "{phase}: hunger dropped on the wire: min_food={} last={}",
        client.stats.min_food,
        client.stats.last_food
    );
    if let Some(player) = server.get_player_by_name(NAME) {
        assert_eq!(
            player.hunger_manager.level.load(),
            20,
            "{phase}: food level"
        );
        assert!(
            (player.hunger_manager.saturation.load() - 20.0).abs() < 0.05,
            "{phase}: saturation {}",
            player.hunger_manager.saturation.load()
        );
        assert!(
            player.hunger_manager.exhaustion.load() < 0.05,
            "{phase}: exhaustion {}",
            player.hunger_manager.exhaustion.load()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn java_26_3_protocol_777_join_start_stop_rejoin() {
    let _guard = E2E_LOCK.lock().await;
    assert_eq!(CURRENT_MC_VERSION, JavaMinecraftVersion::V_26_3);
    assert_eq!(CURRENT_MC_VERSION.protocol_version(), 777);

    let (server, addr, temp, lobby) = boot_server().await.expect("boot Bedwars server");
    eprintln!("live-protocol: listening on {addr}, lobby {lobby:?}");

    let mut client = connect_play(addr).await.expect("first join");
    client
        .pump_while(&server, Duration::from_secs(20), |c| {
            near(c.position, lobby, 2.5) && !c.stats.chunks.is_empty() && match_has_human()
        })
        .await
        .unwrap_or_else(|err| {
            panic!(
                "join lobby: {err} pos={:?} tps={:?} chunks={} human={}",
                client.position,
                client.stats.teleports,
                client.stats.chunks.len(),
                match_has_human()
            )
        });
    assert!(
        client.stats.disconnects.is_empty(),
        "kicked on join: {:?}",
        client.stats.disconnects
    );
    assert!(
        near(client.position, lobby, 2.5),
        "join position {:?} is not the lobby pad {:?}",
        client.position,
        lobby
    );

    let world = server.get_world_from_dimension(&pumpkin_data::dimension::Dimension::OVERWORLD);
    let feet = BlockPos(Vector3::new(
        client.position.x.floor() as i32,
        client.position.y.floor() as i32,
        client.position.z.floor() as i32,
    ));
    let below = world.get_block_state(&BlockPos(Vector3::new(feet.0.x, feet.0.y - 1, feet.0.z)));
    let at_feet = world.get_block_state(&feet);
    let at_head = world.get_block_state(&BlockPos(Vector3::new(feet.0.x, feet.0.y + 1, feet.0.z)));
    assert_footing(below, at_feet, at_head);
    let void_air = world.get_block_state(&BlockPos(Vector3::new(feet.0.x, 0, feet.0.z)));
    assert!(
        void_air.is_air(),
        "y=0 should be void air, not vanilla ground"
    );
    let lobby_chunk = (lobby.x.floor() as i32 >> 4, lobby.z.floor() as i32 >> 4);
    assert!(
        client.stats.chunks.contains(&lobby_chunk),
        "client never received chunk {lobby_chunk:?}, got {:?}",
        client.stats.chunks
    );
    assert_ne!(
        below.id,
        Block::GRASS_BLOCK.default_state.id,
        "lobby pad must not be vanilla grass"
    );
    assert_hunger_full(&server, &client, "waiting lobby");

    let wall = BlockPos(Vector3::new(
        feet.0.x + live_world::LOBBY_PAD_RADIUS,
        feet.0.y,
        feet.0.z,
    ));
    let ceiling = BlockPos(Vector3::new(
        feet.0.x,
        feet.0.y + live_world::LOBBY_WALL_HEIGHT,
        feet.0.z,
    ));
    assert_eq!(
        world.get_block_state(&wall).id,
        Block::BARRIER.default_state.id,
        "waiting lobby must be enclosed in barrier walls"
    );
    assert_eq!(
        world.get_block_state(&ceiling).id,
        Block::BARRIER.default_state.id,
        "waiting lobby must have a barrier ceiling"
    );
    for dy in 0..live_world::LOBBY_WALL_HEIGHT {
        let col = world.get_block_state(&BlockPos(Vector3::new(
            feet.0.x + live_world::LOBBY_PAD_RADIUS,
            feet.0.y + dy,
            feet.0.z,
        )));
        assert_eq!(
            col.id,
            Block::BARRIER.default_state.id,
            "barrier wall height {dy}"
        );
    }

    for i in 0..2_000 {
        live_tick(&server);
        if i % 40 == 0 {
            client
                .pump_while(&server, Duration::from_millis(80), |_| true)
                .await
                .ok();
        }
    }
    client
        .pump_while(&server, Duration::from_millis(200), |_| true)
        .await
        .ok();
    assert!(
        live_world::is_bright_day(&world),
        "world must stay daytime after 2000 ticks (time={} raining={})",
        world.get_time_of_day(),
        world.is_raining()
    );
    assert_eq!(
        world.get_time_of_day().rem_euclid(24_000),
        live_world::NOON_TICK,
        "clock should stay pinned at noon"
    );

    let maps_overlay = temp.path().join("maps");
    runtime::lock().config.maps_dir = maps_overlay.to_string_lossy().into_owned();
    client
        .send_packet(&SChatCommand { command: "bw edit" })
        .await
        .expect("send /bw edit");
    client
        .pump_while(&server, Duration::from_secs(8), |_| {
            server
                .get_player_by_name(NAME)
                .is_some_and(|p| p.gamemode.load() == GameMode::Creative)
        })
        .await
        .expect("/bw edit creative");
    let (orig_shop, orig_bed) = runtime::lock()
        .r#match
        .as_ref()
        .map(|m| (m.map.red.shop, m.map.red.bed))
        .unwrap_or((
            crate::map::Vec3::new(4.0, 73.0, 80.0),
            crate::map::Vec3::new(0.0, 72.0, 80.0),
        ));
    let shop_cell = orig_shop.block();
    let expect_shop = crate::edit::standing_at(shop_cell);
    if let Some(player) = server.get_player_by_name(NAME) {
        assert_eq!(player.gamemode.load(), GameMode::Creative);
        let labels: Vec<String> = (0..7)
            .map(|slot| player.inventory.get_slot(slot).get_hover_name())
            .collect();
        for want in crate::edit::MARKER_LABELS {
            assert!(
                labels.iter().any(|l| l.contains(want)),
                "missing {want} sign in hotbar {labels:?}"
            );
        }
        let marked = runtime::lock().record_edit_marker(
            shop_cell,
            crate::edit::MarkerKind::Shop,
            Some(crate::team::TeamColor::Red),
            45.0,
        );
        assert!(
            marked
                .as_ref()
                .is_some_and(|m| m.contains("Red") && m.contains("Item Shop")),
            "nearest-team shop mark: {marked:?}"
        );
        let typed = runtime::lock().record_edit_marker(
            (36, 72, 36),
            crate::edit::MarkerKind::Diamond,
            None,
            0.0,
        );
        assert!(
            typed.as_ref().is_some_and(|m| m.contains("Diamond")),
            "diamond gen mark: {typed:?}"
        );
    }
    client
        .send_packet(&SChatCommand { command: "bw save" })
        .await
        .expect("send /bw save");
    client
        .pump_while(&server, Duration::from_secs(8), |_| {
            runtime::lock().edit.is_none()
        })
        .await
        .expect("/bw save");
    let saved = maps_overlay.join("eastwood/map.toml");
    assert!(
        saved.is_file(),
        " /bw save should write {}",
        saved.display()
    );
    let reloaded = crate::map::MapConfig::load_path(&saved).expect("saved map.toml");
    assert!(
        (reloaded.red.shop.x - expect_shop.x).abs() < 0.01
            && (reloaded.red.shop.z - expect_shop.z).abs() < 0.01,
        "saved shop {:?} want {expect_shop:?}",
        reloaded.red.shop
    );
    assert_eq!(reloaded.red.shop_yaw, Some(45.0));
    assert_eq!(reloaded.red.bed.x, orig_bed.x, "beds must stay untouched");
    assert!(
        reloaded
            .diamonds
            .iter()
            .any(|d| (d.x - 36.5).abs() < 0.01 && (d.z - 36.5).abs() < 0.01),
        "diamond gen should round-trip, got {:?}",
        reloaded.diamonds
    );
    if let Some(player) = server.get_player_by_name(NAME) {
        assert_eq!(player.gamemode.load(), GameMode::Survival);
    }

    bw_command(&mut client, &server, "bw start")
        .await
        .unwrap_or_else(|err| panic!("{err}"));
    assert_eq!(
        match_phase(),
        Some(MatchPhase::Playing),
        "/bw start left phase={:?} human={}",
        match_phase(),
        match_has_human()
    );

    let island = human_island().expect("human combatant after /bw start");
    {
        let rt = runtime::lock();
        let live_shop = rt.r#match.as_ref().expect("match after start").map.red.shop;
        assert!(
            (live_shop.x - expect_shop.x).abs() < 0.01
                && (live_shop.z - expect_shop.z).abs() < 0.01,
            "next /bw start should use annotated shop, got {live_shop:?}"
        );
        assert!(
            rt.npc_anchors
                .iter()
                .any(|a| (a.x - expect_shop.x).abs() < 0.2 && (a.z - expect_shop.z).abs() < 0.2),
            "item-shop villager should stand at annotated shop, anchors={:?}",
            rt.npc_anchors
                .iter()
                .map(|a| (a.x, a.y, a.z))
                .collect::<Vec<_>>()
        );
    }

    let island_chunk = (island.x.floor() as i32 >> 4, island.z.floor() as i32 >> 4);
    let started = client
        .pump_while(&server, Duration::from_secs(25), |c| {
            near(c.position, island, 3.0)
                && c.stats.wooden_sword
                && c.stats.leather_armor >= 4
                && c.stats.scoreboard
                && (c.stats.player_spawns > 0 || c.stats.player_info > 0)
                && c.stats.villager_spawns > 0
                && c.stats.item_spawns > 0
                && c.stats.chunks.contains(&island_chunk)
        })
        .await;
    if let Err(err) = started {
        let bot_n = runtime::lock().bots.entities.len();
        let entities = world.entities.load();
        let mut kinds = Vec::new();
        for entity in entities.iter() {
            let e = entity.get_entity();
            kinds.push(format!(
                "{}@{:?} chunk={:?}",
                e.entity_type.resource_name,
                e.pos.load(),
                e.chunk_pos.load()
            ));
        }
        let hot: Vec<(usize, u32)> = client
            .stats
            .packet_ids
            .iter()
            .enumerate()
            .filter(|(_, n)| **n > 0)
            .map(|(id, n)| (id, *n))
            .collect();
        let island_pos = Vector2::new(island_chunk.0, island_chunk.1);
        let island_loaded = world.level.loaded_chunks.contains_key(&island_pos);
        let loaded_n = world.level.loaded_chunks.len();
        let (pending, in_flight, ready) = world
            .players
            .load()
            .iter()
            .next()
            .map(|player| {
                let sender = player
                    .chunk_sender
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                (
                    sender.pending_chunks.len(),
                    sender.in_flight_batches,
                    sender.is_chunk_ready(&island_pos),
                )
            })
            .unwrap_or((0, 0, false));
        panic!(
            "/bw start: {err} pos={:?} island={:?} tps={:?} sword={} leather={} score={} players={} villagers={} items={} info={} spawn_ok={} spawn_fail={} types={:?} moves={} island_chunk={island_chunk:?} chunks={:?} server_bots={bot_n} live={} batch_ends={} island_loaded={island_loaded} loaded={loaded_n} pending={pending} in_flight={in_flight} ready={ready} packet_ids={hot:?} kinds={kinds:?}",
            client.position,
            island,
            client.stats.teleports,
            client.stats.wooden_sword,
            client.stats.leather_armor,
            client.stats.scoreboard,
            client.stats.player_spawns,
            client.stats.villager_spawns,
            client.stats.item_spawns,
            client.stats.player_info,
            client.stats.spawn_ok,
            client.stats.spawn_fail,
            client.stats.spawn_types,
            client.stats.entity_moves,
            client.stats.chunks,
            entities.len(),
            client.stats.batch_ends,
        );
    }

    let stay = Instant::now();
    client
        .pump_while(&server, Duration::from_secs(12), |c| {
            stay.elapsed() >= Duration::from_secs(2) && c.stats.disconnects.is_empty()
        })
        .await
        .expect("stay connected for live ticks");

    assert!(
        client.stats.disconnects.is_empty(),
        "kicked after /bw start: {:?}",
        client.stats.disconnects
    );
    assert!(
        client.stats.min_health >= 19.0,
        "suffocation or other damage on the wire: health {}",
        client.stats.min_health
    );
    assert_hunger_full(&server, &client, "active match");
    assert!(
        client.stats.score_names.contains("bw00"),
        "sidebar dummy ids, got {:?}",
        client.stats.score_names
    );
    assert!(
        client.stats.score_names.contains("bw13"),
        "footer dummy id missing: {:?}",
        client.stats.score_names
    );
    assert!(
        !client
            .stats
            .score_names
            .iter()
            .any(|n| n.contains(" in ") || n.contains("Diamond II")),
        "countdown text must not be a score entity name: {:?}",
        client.stats.score_names
    );
    let lobby_in_play = runtime::lock()
        .r#match
        .as_ref()
        .is_some_and(|m| m.map.lobby.y <= m.map.build_max.y + 0.5);
    if lobby_in_play {
        assert!(
            world.get_block_state(&wall).is_air(),
            "lobby cage in the play volume must clear on /bw start"
        );
        assert!(
            world.get_block_state(&ceiling).is_air(),
            "lobby cage ceiling must clear on /bw start"
        );
    }
    assert!(
        client.stats.max_villager_drift < 0.01,
        "shopkeepers drifted {:.4} blocks",
        client.stats.max_villager_drift
    );

    let screens_before_shop = client.stats.open_screens;
    let shop_team = runtime::lock()
        .r#match
        .as_ref()
        .and_then(|m| m.players.iter().find(|p| !p.bot).map(|p| p.team))
        .unwrap_or(crate::team::TeamColor::Red);
    let iron_after_insert = server.get_player_by_name(NAME).map_or(4, |player| {
        let mut iron = ItemStack::new(4, &Item::IRON_INGOT);
        player.inventory.insert_stack_anywhere(&mut iron);
        runtime::lock().open_item_shop(&player);
        player.inventory.count_item(&Item::IRON_INGOT)
    });
    client
        .pump_while(&server, Duration::from_secs(10), |c| {
            c.stats.open_screens > screens_before_shop
        })
        .await
        .expect("item shop OpenScreen");
    let screens_after_open = client.stats.open_screens;
    client
        .send_packet(&SClickSlot {
            sync_id: VarInt(client.stats.last_sync_id),
            revision: VarInt(0),
            slot: 19,
            button: SClickSlot::BUTTON_LEFT,
            mode: SlotActionType::Pickup,
            length_of_array: VarInt(0),
            array_of_changed_slots: Vec::new(),
            carried_item: OptionalItemStackHash(None),
        })
        .await
        .expect("click wool");
    client
        .pump_while(&server, Duration::from_secs(2), |_| {
            server
                .get_player_by_name(NAME)
                .is_some_and(|player| player.inventory.count_item(shop_team.wool_item()) >= 16)
        })
        .await
        .expect("wool grant after shop click");
    if let Some(player) = server.get_player_by_name(NAME) {
        let iron = player.inventory.count_item(&Item::IRON_INGOT);
        let wool = player.inventory.count_item(shop_team.wool_item());
        assert_eq!(wool, 16, "wool grant is 16 team wool");
        assert!(
            iron < iron_after_insert,
            "wool costs 4 iron (had {iron_after_insert}, now {iron})"
        );
    }
    let screens_after_click = client.stats.open_screens;
    client
        .pump_while(&server, Duration::from_secs(2), |c| {
            c.stats.open_screens > screens_after_open
        })
        .await
        .ok();
    assert_eq!(
        client.stats.open_screens, screens_after_click,
        "shop click must not send another OpenScreen (cursor reset)"
    );
    let iron_before_loot = server
        .get_player_by_name(NAME)
        .map(|p| p.inventory.count_item(&Item::IRON_INGOT))
        .unwrap_or(0);
    {
        let mut rt = runtime::lock();
        let m = rt.r#match.as_mut().expect("playing match");
        let human = m
            .players
            .iter()
            .position(|p| !p.bot)
            .expect("human combatant");
        let bot = m
            .players
            .iter()
            .position(|p| p.bot && p.team != m.players[human].team && p.is_alive())
            .expect("enemy bot");
        m.players[bot].inv.iron = 12;
        m.players[bot].inv.gold = 4;
        m.players[bot].inv.diamond = 2;
        m.players[bot].inv.emerald = 1;
        m.kill(bot, Some(human), "melee");
    }
    client
        .pump_while(&server, Duration::from_secs(8), |_| {
            server.get_player_by_name(NAME).is_some_and(|player| {
                player.inventory.count_item(&Item::IRON_INGOT) >= iron_before_loot + 12
                    && player.inventory.count_item(&Item::GOLD_INGOT) >= 4
                    && player.inventory.count_item(&Item::DIAMOND) >= 2
                    && player.inventory.count_item(&Item::EMERALD) >= 1
            })
        })
        .await
        .expect("kill loot ItemStacks in live PlayerInventory");
    if let Some(player) = server.get_player_by_name(NAME) {
        assert!(
            player.inventory.count_item(&Item::IRON_INGOT) >= iron_before_loot + 12,
            "killer live iron"
        );
        assert!(
            player.inventory.count_item(&Item::GOLD_INGOT) >= 4,
            "killer live gold"
        );
        assert!(
            player.inventory.count_item(&Item::DIAMOND) >= 2,
            "killer live diamonds"
        );
        assert!(
            player.inventory.count_item(&Item::EMERALD) >= 1,
            "killer live emerald"
        );
    }
    assert!(
        near(client.position, island, 3.0),
        "after /bw start at {:?} not island {:?}",
        client.position,
        island
    );
    let feet = BlockPos(Vector3::new(
        client.position.x.floor() as i32,
        client.position.y.floor() as i32,
        client.position.z.floor() as i32,
    ));
    let below = world.get_block_state(&BlockPos(Vector3::new(feet.0.x, feet.0.y - 1, feet.0.z)));
    let at_feet = world.get_block_state(&feet);
    let at_head = world.get_block_state(&BlockPos(Vector3::new(feet.0.x, feet.0.y + 1, feet.0.z)));
    assert_footing(below, at_feet, at_head);
    assert!(
        client.stats.wooden_sword,
        "client never received a wooden sword"
    );
    assert!(
        client.stats.leather_armor >= 4,
        "client leather armor pieces: {}",
        client.stats.leather_armor
    );
    assert!(
        client.stats.scoreboard,
        "client never received sidebar packets"
    );
    assert!(
        client.stats.player_spawns > 0 || client.stats.player_info > 0,
        "no bot player entities or tab-list adds on the wire (spawns={} info={} types={:?} fail={})",
        client.stats.player_spawns,
        client.stats.player_info,
        client.stats.spawn_types,
        client.stats.spawn_fail
    );
    assert!(
        client.stats.villager_spawns > 0,
        "no shopkeeper/upgrades NPCs on the wire"
    );
    assert!(
        client.stats.item_spawns > 0,
        "no forged item entities on the wire"
    );
    assert!(
        client.stats.entity_moves > 0 || client.stats.block_updates > 0,
        "bots never moved or placed on the wire (moves={} blocks={})",
        client.stats.entity_moves,
        client.stats.block_updates
    );
    assert!(
        runtime::lock()
            .r#match
            .as_ref()
            .is_some_and(|m| m.phase == MatchPhase::Playing),
        "match should be Playing"
    );

    if let Some(player) = server.get_player_by_name(NAME) {
        assert_eq!(
            player.inventory.held_item().item.registry_key,
            "wooden_sword"
        );
    }

    let void_y = runtime::lock()
        .r#match
        .as_ref()
        .map(|m| m.arena.void_y)
        .unwrap_or(0);
    if let Some(player) = server.get_player_by_name(NAME) {
        live_world::teleport_player(
            &player,
            Vector3::new(island.x, f64::from(void_y) - 4.0, island.z),
        );
    }
    client
        .pump_while(&server, Duration::from_secs(20), |c| {
            c.position.y < island.y - 8.0
                || c.stats
                    .teleports
                    .iter()
                    .any(|(_, pos)| pos.y < island.y - 8.0)
        })
        .await
        .expect("fall below void_y");
    client
        .pump_while(&server, Duration::from_secs(20), |c| {
            near(c.position, island, 3.5) && c.position.y > island.y - 2.0
        })
        .await
        .unwrap_or_else(|err| {
            panic!(
                "void respawn: {err} pos={:?} island={:?} lobby={lobby:?}",
                client.position, island
            )
        });
    assert!(
        near(client.position, island, 3.5),
        "void death must respawn on the team island {:?}, not lobby {:?}; got {:?}",
        island,
        lobby,
        client.position
    );
    assert!(
        !near(client.position, lobby, 4.0) || near(island, lobby, 4.0),
        "void respawn landed in the lobby {:?}",
        client.position
    );
    assert_hunger_full(&server, &client, "after void respawn");
    if let Some(player) = server.get_player_by_name(NAME) {
        assert!(
            (player.living_entity.health.load() - 20.0).abs() < 0.1,
            "void respawn health {}",
            player.living_entity.health.load()
        );
    }

    bw_command(&mut client, &server, "bw stop")
        .await
        .expect("/bw stop");
    assert_ne!(
        match_phase(),
        Some(MatchPhase::Playing),
        "/bw stop left phase={:?}",
        match_phase()
    );
    client
        .pump_while(&server, Duration::from_secs(12), |c| {
            near(c.position, lobby, 3.0)
        })
        .await
        .unwrap_or_else(|err| {
            panic!(
                "/bw stop return to lobby: {err} pos={:?} lobby={lobby:?}",
                client.position
            )
        });
    assert!(
        near(client.position, lobby, 3.0),
        "/bw stop should teleport back to the lobby {:?}, got {:?}",
        lobby,
        client.position
    );

    bw_command(&mut client, &server, "bw start")
        .await
        .expect("second /bw start");
    client
        .pump_while(&server, Duration::from_secs(20), |_| {
            runtime::lock()
                .r#match
                .as_ref()
                .is_some_and(|m| m.phase == MatchPhase::Playing)
        })
        .await
        .expect("second /bw start");
    assert!(
        client.stats.disconnects.is_empty(),
        "kicked on stop/start reset: {:?}",
        client.stats.disconnects
    );

    eprintln!(
        "live-protocol first session: tps={:?} chunks={} players={} villagers={} items={} moves={} blocks={} sword={} leather={} score={} batch_ends={} min_health={} food={} drift={:.4} opens={} heads={} swings={}",
        client.stats.teleports,
        client.stats.chunks.len(),
        client.stats.player_spawns,
        client.stats.villager_spawns,
        client.stats.item_spawns,
        client.stats.entity_moves,
        client.stats.block_updates,
        client.stats.wooden_sword,
        client.stats.leather_armor,
        client.stats.scoreboard,
        client.stats.batch_ends,
        client.stats.min_health,
        client.stats.min_food,
        client.stats.max_villager_drift,
        client.stats.open_screens,
        client.stats.head_rots,
        client.stats.swings
    );

    drop(client);
    let leave_start = Instant::now();
    while server.get_player_count() > 0 && leave_start.elapsed() < Duration::from_secs(5) {
        live_tick(&server);
        sleep(Duration::from_millis(20)).await;
    }

    let mut client = connect_play(addr).await.expect("rejoin");
    client
        .pump_while(&server, Duration::from_secs(20), |c| {
            c.stats.teleports.len() >= 2 && c.stats.disconnects.is_empty()
        })
        .await
        .unwrap_or_else(|err| {
            panic!(
                "rejoin: {err} tps={:?} disconnects={:?}",
                client.stats.teleports, client.stats.disconnects
            )
        });
    assert!(
        client.stats.disconnects.is_empty(),
        "kicked on rejoin: {:?}",
        client.stats.disconnects
    );
    assert!(
        client.stats.teleports.len() >= 2,
        "rejoin never confirmed the queued island teleport: {:?}",
        client.stats.teleports
    );

    eprintln!(
        "live-protocol rejoin: tps={:?} chunks={} disconnects={:?} min_health={}",
        client.stats.teleports,
        client.stats.chunks.len(),
        client.stats.disconnects,
        client.stats.min_health
    );
    let _ = addr;
}

async fn wait_player_count(server: &Arc<Server>, n: usize) {
    let start = Instant::now();
    while server.get_player_count() > n && start.elapsed() < Duration::from_secs(5) {
        live_tick(server);
        sleep(Duration::from_millis(20)).await;
    }
}

/// Chat commands run on a Tokio spawn-task. Wait until THIS command finishes
/// before sending the next, or `/bw map eastwood` (already the default map)
/// returns immediately while Anvil reload still races `/bw start`.
async fn bw_command(
    client: &mut LiveClient,
    server: &Arc<Server>,
    cmd: &str,
) -> Result<(), String> {
    let seq = runtime::lock().command_seq;
    client.send_packet(&SChatCommand { command: cmd }).await?;
    client
        .pump_while(server, Duration::from_secs(60), |_| {
            runtime::lock().command_seq != seq
        })
        .await
        .map_err(|err| {
            format!(
                "/{cmd}: {err} phase={:?} bots={} seq={}->{}",
                match_phase(),
                runtime::lock()
                    .r#match
                    .as_ref()
                    .map(|m| m.players.iter().filter(|p| p.bot).count())
                    .unwrap_or(0),
                seq,
                runtime::lock().command_seq
            )
        })
}

/// Studio: client 1 start/stop/map/start/stop/leave, then Synvox `/bw start` still
/// has 15 bots in the world. Annotated Eastwood puts Blue 134 blocks from Red, so
/// only bots inside the 128-block tracking range appear on the wire from Red spawn.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn java_26_3_bots_survive_stop_map_and_fresh_session() {
    let _guard = E2E_LOCK.lock().await;
    let (server, addr, _temp, lobby) = boot_server().await.expect("boot Bedwars server");

    let maps = maps_dir();
    assert!(
        maps.join("eastwood/region").is_dir(),
        "Studio sequence needs the fetched Eastwood Anvil world at {}/eastwood/region",
        maps.display()
    );
    {
        let rt = runtime::lock();
        let n = rt.r#match.as_ref().map(|m| m.arena.live.len()).unwrap_or(0);
        assert!(
            n > 1_000,
            "boot must load the real Eastwood Anvil stamp, arena cells={n}"
        );
    }

    let mut smoke = connect_play_as(addr, "BedwarsSmoke")
        .await
        .expect("BedwarsSmoke join");
    smoke
        .pump_while(&server, Duration::from_secs(20), |c| {
            near(c.position, lobby, 2.5) && match_has_human() && !c.stats.chunks.is_empty()
        })
        .await
        .expect("BedwarsSmoke lobby");

    for cmd in [
        "bw start",
        "bw stop",
        "bw map eastwood",
        "bw start",
        "bw stop",
    ] {
        bw_command(&mut smoke, &server, cmd)
            .await
            .unwrap_or_else(|err| panic!("{err}"));
        let rt = runtime::lock();
        let m = rt.r#match.as_ref().expect("match after /{cmd}");
        if cmd.contains("start") {
            assert_eq!(
                m.phase,
                MatchPhase::Playing,
                "/{cmd} left phase={:?} bots={}",
                m.phase,
                m.players.iter().filter(|p| p.bot).count()
            );
            assert_eq!(
                m.players.iter().filter(|p| p.bot).count(),
                15,
                "/{cmd} should fill 15 bots"
            );
        } else {
            assert_ne!(
                m.phase,
                MatchPhase::Playing,
                "/{cmd} should leave the match idle, phase={:?}",
                m.phase
            );
        }
        if cmd.contains("map") {
            assert!(
                m.map.name.eq_ignore_ascii_case("eastwood"),
                "map name {}",
                m.map.name
            );
            assert!(
                m.arena.live.len() > 1_000,
                "/bw map eastwood must keep the Anvil stamp, cells={}",
                m.arena.live.len()
            );
        }
        drop(rt);
    }
    drop(smoke);
    wait_player_count(&server, 0).await;

    let mut synvox = connect_play_as(addr, "Synvox").await.expect("Synvox join");
    synvox
        .pump_while(&server, Duration::from_secs(20), |c| {
            near(c.position, lobby, 2.5)
                && runtime::lock()
                    .r#match
                    .as_ref()
                    .is_some_and(|m| m.players.iter().any(|p| p.name == "Synvox"))
        })
        .await
        .expect("Synvox lobby");

    bw_command(&mut synvox, &server, "bw start")
        .await
        .expect("Synvox /bw start");
    synvox
        .pump_while(&server, Duration::from_secs(25), |_| {
            let rt = runtime::lock();
            rt.r#match
                .as_ref()
                .is_some_and(|m| m.phase == MatchPhase::Playing && m.players.iter().filter(|p| p.bot).count() == 15)
                && rt.bots.entities.len() >= 15
        })
        .await
        .unwrap_or_else(|err| {
            let rt = runtime::lock();
            panic!(
                "Synvox /bw start bots missing: {err} phase={:?} wire_spawns={} visible={} presence={} roster_bots={} kinds_fail={}",
                rt.r#match.as_ref().map(|m| m.phase),
                synvox.stats.player_spawns,
                synvox.stats.player_visible.len(),
                rt.bots.entities.len(),
                rt.r#match
                    .as_ref()
                    .map(|m| m.players.iter().filter(|p| p.bot).count())
                    .unwrap_or(0),
                synvox.stats.spawn_fail
            )
        });

    let red_spawn = {
        let rt = runtime::lock();
        let m = rt.r#match.as_ref().expect("playing");
        live_world::exact_spawn(m.map.red.spawn)
    };
    synvox
        .pump_while(&server, Duration::from_secs(12), |c| {
            near(c.position, red_spawn, 6.0)
        })
        .await
        .unwrap_or_else(|err| {
            panic!(
                "Synvox never reached Red spawn: {err} pos={:?} red={red_spawn:?}",
                synvox.position
            )
        });

    let stay = Instant::now();
    synvox
        .pump_while(&server, Duration::from_secs(12), |c| {
            stay.elapsed() >= Duration::from_secs(5)
                && c.stats.disconnects.is_empty()
                && c.stats.player_visible.len() >= 11
        })
        .await
        .unwrap_or_else(|err| {
            panic!(
                "stay after Synvox start: {err} visible={} spawns={} removed={} moves={}",
                synvox.stats.player_visible.len(),
                synvox.stats.player_spawns,
                synvox.stats.removed_entity_ids.len(),
                synvox.stats.entity_moves
            )
        });

    let rt = runtime::lock();
    let m = rt.r#match.as_ref().expect("match");
    assert_eq!(m.phase, MatchPhase::Playing);
    let bots: Vec<_> = m.players.iter().filter(|p| p.bot).collect();
    assert_eq!(bots.len(), 15, "roster bots");
    assert!(
        bots.iter().all(|p| p.is_alive()),
        "all 15 bots must be alive, void_deaths={:?}",
        bots.iter()
            .map(|p| (p.name.as_str(), p.void_deaths, p.y))
            .collect::<Vec<_>>()
    );
    assert_eq!(rt.bots.entities.len(), 15, "presence puppets");
    let world = server.get_world_from_dimension(&pumpkin_data::dimension::Dimension::OVERWORLD);
    for (&uuid, &id) in &rt.bots.entities {
        assert!(
            world.get_entity_by_id(id).is_some(),
            "bot {uuid} entity {id} missing from the world"
        );
    }

    let red_team = crate::team::TeamColor::Red;
    let red_bots: Vec<_> = m
        .players
        .iter()
        .filter(|p| p.bot && p.team == red_team)
        .collect();
    assert_eq!(red_bots.len(), 3, "three Red teammates");
    let spawn = m.map.red.spawn;
    let forge = m.map.red.forge;
    let shop = m.map.red.shop;
    for bot in &red_bots {
        let to_spawn = (bot.x - spawn.x).hypot(bot.z - spawn.z);
        let to_forge = (bot.x - forge.x).hypot(bot.z - forge.z);
        let to_shop = (bot.x - shop.x).hypot(bot.z - shop.z);
        assert!(
            to_spawn < 14.0 || to_forge < 10.0 || to_shop < 10.0,
            "{} left Red island: spawn_d={to_spawn:.1} pos=({:.1},{:.1},{:.1})",
            bot.name,
            bot.x,
            bot.y,
            bot.z
        );
        assert!(
            bot.y > f64::from(m.arena.void_y) + 8.0,
            "{} fell toward the void y={}",
            bot.name,
            bot.y
        );
        let Some(&id) = rt.bots.entities.get(&bot.id.0) else {
            panic!("{} has no presence entity", bot.name);
        };
        assert!(
            synvox.stats.player_visible.contains(&id),
            "{} (entity {id}) must be on the wire at Red spawn pos=({:.1},{:.1},{:.1})",
            bot.name,
            bot.x,
            bot.y,
            bot.z
        );
        assert!(
            !synvox.stats.removed_entity_ids.contains(&id)
                || synvox.stats.player_visible.contains(&id),
            "{} entity {id} was RemoveEntities'd and never re-spawned",
            bot.name
        );
        if let Some(wire) = synvox.stats.player_spawn_pos.get(&id) {
            let d = (wire.x - spawn.x).hypot(wire.z - spawn.z);
            assert!(
                d < 16.0,
                "{} wire spawn {:?} is not near Red pad {:?}",
                bot.name,
                wire,
                spawn
            );
        }
    }
    assert!(
        red_bots.iter().any(|p| {
            let start = (p.x - spawn.x).hypot(p.z - spawn.z);
            start > 0.4 || p.visited_forge || p.shop_ticks > 0
        }),
        "Red bots never left the spawn pad toward forge/shop"
    );

    let observer = synvox.position;
    let mut in_range = 0usize;
    for bot in &bots {
        let Some(&id) = rt.bots.entities.get(&bot.id.0) else {
            panic!("{} has no presence entity", bot.name);
        };
        let dist = xyz_dist(observer, bot.x, bot.y, bot.z);
        if dist < ENTITY_TRACKING_RANGE {
            in_range += 1;
            assert!(
                synvox.stats.player_visible.contains(&id),
                "{} at dist {dist:.1} is inside tracking range but missing on the wire (entity {id})",
                bot.name
            );
        }
    }
    assert!(
        in_range >= 11,
        "annotated Eastwood from Red should see at least 11 bots in range, saw {in_range} (visible={} spawns={})",
        synvox.stats.player_visible.len(),
        synvox.stats.player_spawns
    );
    assert!(
        synvox.stats.player_info > 0,
        "tab list never received bot adds"
    );
    drop(rt);
}
