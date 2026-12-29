//! Plugin event hooks: tick, join, beds, shops, explosions.

use std::sync::Arc;

use pumpkin_core::entity::EntityBase;
use pumpkin_core::entity::player::TitleMode;
use pumpkin_core::plugin::api::events::Cancellable;
use pumpkin_core::plugin::api::events::block::block_break::BlockBreakEvent;
use pumpkin_core::plugin::api::events::block::block_place::BlockPlaceEvent;
use pumpkin_core::plugin::api::events::block::sign_change::SignChangeEvent;
use pumpkin_core::plugin::api::events::entity::entity_damage::EntityDamageEvent;
use pumpkin_core::plugin::api::events::entity::entity_damage_by_entity::EntityDamageByEntityEvent;
use pumpkin_core::plugin::api::events::entity::entity_death::{EntityDeathEvent, PlayerDeathEvent};
use pumpkin_core::plugin::api::events::entity::entity_exhaustion::EntityExhaustionEvent;
use pumpkin_core::plugin::api::events::player::inventory_close::InventoryCloseEvent;
use pumpkin_core::plugin::api::events::player::inventory_interact::InventoryClickEvent;
use pumpkin_core::plugin::api::events::player::player_bed::PlayerBedEnterEvent;
use pumpkin_core::plugin::api::events::player::player_interact_entity_event::PlayerInteractEntityEvent;
use pumpkin_core::plugin::api::events::player::player_interact_event::{
    InteractAction, PlayerInteractEvent,
};
use pumpkin_core::plugin::api::events::player::player_join::PlayerJoinEvent;
use pumpkin_core::plugin::api::events::player::player_leave::PlayerLeaveEvent;
use pumpkin_core::plugin::api::events::player::player_spawn_change::PlayerSpawnChangeEvent;
use pumpkin_core::plugin::api::events::server::ServerTickEndEvent;
use pumpkin_core::plugin::api::events::server::ServerTickStartEvent;
use pumpkin_core::plugin::{EventHandler, EventPriority, Payload, PluginFuture, TypedEventHandler};
use pumpkin_core::server::Server;
use pumpkin_data::Block;
use pumpkin_data::damage::DamageType;
use pumpkin_data::item::Item;
use pumpkin_protocol::java::server::play::ActionType;
use pumpkin_util::math::position::BlockPos;
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;

use crate::arena::BreakResult;
use crate::gui::{self, OpenGui, ShopAction};
use crate::npc;
use crate::player::PlayerId;
use crate::runtime;
use crate::shop::BuyResult;
use crate::upgrades::UpgradeBuy;

pub fn register(server: &Server) {
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(TickHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(TickEndHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(ExhaustionHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(CloseHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(JoinHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(LeaveHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(BreakHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(PlaceHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(DamageHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(VoidDamageHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(DeathHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(PlayerDeathHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(NpcHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(ClickHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(UseHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(SpawnChangeHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(BedEnterHandler),
            priority: EventPriority::High,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
    push(
        server,
        Arc::new(TypedEventHandler {
            handler: Arc::new(SignHandler),
            priority: EventPriority::Normal,
            blocking: true,
            source: Some("bedwars".to_owned()),
            _phantom: std::marker::PhantomData,
        }),
    );
}

fn push<E, H>(server: &Server, handler: Arc<TypedEventHandler<E, H>>)
where
    E: Payload + Send + Sync + 'static,
    H: EventHandler<E> + Send + Sync + 'static,
{
    server.plugin_manager.handlers.rcu(|handlers| {
        let mut next = (**handlers).clone();
        next.entry(E::get_name_static())
            .or_default()
            .push(handler.clone());
        Arc::new(next)
    });
}

struct TickHandler;
impl EventHandler<ServerTickStartEvent> for TickHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a mut ServerTickStartEvent,
    ) -> PluginFuture<'a, ()> {
        runtime::lock().tick();
        Box::pin(async {})
    }
}

struct TickEndHandler;
impl EventHandler<ServerTickEndEvent> for TickEndHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        _event: &'a mut ServerTickEndEvent,
    ) -> PluginFuture<'a, ()> {
        runtime::lock().lock_hunger();
        Box::pin(async {})
    }
}

struct ExhaustionHandler;
impl EventHandler<EntityExhaustionEvent> for ExhaustionHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut EntityExhaustionEvent,
    ) -> PluginFuture<'a, ()> {
        event.set_cancelled(true);
        Box::pin(async {})
    }
}

struct CloseHandler;
impl EventHandler<InventoryCloseEvent> for CloseHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut InventoryCloseEvent,
    ) -> PluginFuture<'a, ()> {
        runtime::lock().clear_gui(event.player.gameprofile.id);
        Box::pin(async {})
    }
}

struct JoinHandler;
impl EventHandler<PlayerJoinEvent> for JoinHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerJoinEvent,
    ) -> PluginFuture<'a, ()> {
        runtime::lock().on_join(&event.player);
        Box::pin(async {})
    }
}

struct LeaveHandler;
impl EventHandler<PlayerLeaveEvent> for LeaveHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerLeaveEvent,
    ) -> PluginFuture<'a, ()> {
        let uuid = event.player.gameprofile.id;
        Box::pin(async move {
            runtime::lock().on_leave(uuid);
        })
    }
}

struct BreakHandler;
impl EventHandler<BlockBreakEvent> for BreakHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut BlockBreakEvent,
    ) -> PluginFuture<'a, ()> {
        let Some(player) = event.player.clone() else {
            return Box::pin(async {});
        };
        let pos = event.block_position;
        Box::pin(async move {
            let result = runtime::lock().try_player_break(player.gameprofile.id, pos);
            match result {
                Some(
                    BreakResult::MapProtected
                    | BreakResult::OwnBed
                    | BreakResult::Nothing
                    | BreakResult::BlastProof,
                ) => {
                    event.set_cancelled(true);
                    if result == Some(BreakResult::OwnBed) {
                        player.send_system_message(
                            &TextComponent::text("You cannot break your own bed.")
                                .color_named(NamedColor::Red),
                        );
                    }
                }
                Some(BreakResult::Bed(team)) => {
                    event.set_cancelled(true);
                    player.world().set_block_state(
                        &pos,
                        pumpkin_data::Block::AIR.default_state.id,
                        pumpkin_world::world::BlockFlags::NOTIFY_LISTENERS,
                    );
                    let title = TextComponent::text(format!("{} BED DESTROYED", team.name()))
                        .color_named(NamedColor::Red);
                    for p in player.world().players.load().iter() {
                        p.show_title(&title, &TitleMode::Title);
                        p.send_system_message(&title);
                    }
                }
                Some(BreakResult::Broken(_)) | None => {}
            }
        })
    }
}

struct PlaceHandler;
impl EventHandler<BlockPlaceEvent> for PlaceHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut BlockPlaceEvent,
    ) -> PluginFuture<'a, ()> {
        let player = Arc::clone(&event.player);
        let pos = event.block_position;
        let tnt = event.block_placed.id == Block::TNT.id;
        let sign = crate::edit::is_sign_block(event.block_placed);
        Box::pin(async move {
            if tnt {
                event.set_cancelled(true);
                runtime::lock().player_tnt(player.gameprofile.id, pos);
                return;
            }
            if !runtime::lock().player_place(player.gameprofile.id, pos) {
                event.set_cancelled(true);
                return;
            }
            if sign {
                runtime::lock().on_sign_placed(&player, pos);
            }
        })
    }
}

struct SignHandler;
impl EventHandler<SignChangeEvent> for SignHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut SignChangeEvent,
    ) -> PluginFuture<'a, ()> {
        let player = Arc::clone(&event.player);
        let pos = event.block_pos;
        let lines = event.lines.clone();
        Box::pin(async move {
            runtime::lock().on_sign_text(&player, pos, &lines);
        })
    }
}

struct DamageHandler;
impl EventHandler<EntityDamageByEntityEvent> for DamageHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut EntityDamageByEntityEvent,
    ) -> PluginFuture<'a, ()> {
        let victim = event.entity_id;
        let damager = event.damager_id;
        Box::pin(async move {
            let mut rt = runtime::lock();
            if rt.same_team_entities(damager, victim) {
                event.cancelled = true;
                event.damage = 0.0;
            } else {
                rt.note_combat_tag(damager, victim);
            }
        })
    }
}

struct VoidDamageHandler;
impl EventHandler<EntityDamageEvent> for VoidDamageHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut EntityDamageEvent,
    ) -> PluginFuture<'a, ()> {
        if event.damage_type != DamageType::OUT_OF_WORLD {
            return Box::pin(async {});
        }
        let id = event.entity_id;
        Box::pin(async move {
            if runtime::lock().cancel_void_damage(id) {
                event.set_cancelled(true);
                event.damage = 0.0;
            }
        })
    }
}

struct DeathHandler;
impl EventHandler<EntityDeathEvent> for DeathHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut EntityDeathEvent,
    ) -> PluginFuture<'a, ()> {
        let id = event.entity_id;
        Box::pin(async move {
            runtime::lock().note_death(id);
        })
    }
}

struct PlayerDeathHandler;
impl EventHandler<PlayerDeathEvent> for PlayerDeathHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerDeathEvent,
    ) -> PluginFuture<'a, ()> {
        let player = Arc::clone(&event.player);
        Box::pin(async move {
            if runtime::lock().handle_player_death(&player) {
                event.set_cancelled(true);
            }
        })
    }
}

struct NpcHandler;
impl EventHandler<PlayerInteractEntityEvent> for NpcHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerInteractEntityEvent,
    ) -> PluginFuture<'a, ()> {
        Box::pin(async move {
            if event.action != ActionType::Interact && event.action != ActionType::InteractAt {
                return;
            }
            let target = event.target.get_entity();
            if npc::is_shop(target) {
                event.set_cancelled(true);
                runtime::lock().open_item_shop(&event.player);
            } else if npc::is_upgrades(target) {
                event.set_cancelled(true);
                runtime::lock().open_team_upgrades(&event.player);
            }
        })
    }
}

struct ClickHandler;
impl EventHandler<InventoryClickEvent> for ClickHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut InventoryClickEvent,
    ) -> PluginFuture<'a, ()> {
        let player = Arc::clone(&event.player);
        let slot = event.slot;
        Box::pin(async move {
            let uuid = player.gameprofile.id;
            let Some(open) = runtime::lock().open_gui(uuid) else {
                return;
            };
            event.set_cancelled(true);
            match open {
                OpenGui::Shop(cat) => match gui::shop_click(cat, slot) {
                    Some(ShopAction::OpenCategory(next)) => {
                        runtime::lock().switch_shop_tab(&player, next);
                    }
                    Some(ShopAction::Buy(item)) => {
                        let msg = runtime::lock().buy_for_player(&player, item);
                        player.send_system_message(
                            &TextComponent::text(msg).color_named(NamedColor::Gold),
                        );
                    }
                    None => {}
                },
                OpenGui::Upgrades => {
                    if let Some(kind) = gui::upgrade_click(slot) {
                        let msg = runtime::lock().upgrade_for_player(&player, kind);
                        player.send_system_message(
                            &TextComponent::text(msg).color_named(NamedColor::Gold),
                        );
                    }
                }
            }
        })
    }
}

struct UseHandler;
impl EventHandler<PlayerInteractEvent> for UseHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerInteractEvent,
    ) -> PluginFuture<'a, ()> {
        Box::pin(async move {
            if event.action == InteractAction::RightClickBlock
                && is_bed_block(event.block)
                && runtime::lock().r#match.is_some()
            {
                let sneaking = event.player.get_entity().is_sneaking();
                let main_empty = event.player.inventory.held_item().is_empty();
                let off_empty = event.player.inventory.off_hand_item().is_empty();
                if should_cancel_bed_use(sneaking, main_empty, off_empty) {
                    event.set_cancelled(true);
                }
            }
            if !event.action.is_right_click() {
                return;
            }
            let held = event.player.inventory.held_item();
            if held.item.id == Item::FIRE_CHARGE.id {
                runtime::lock().player_fireball(event.player.gameprofile.id);
            }
        })
    }
}

struct SpawnChangeHandler;
impl EventHandler<PlayerSpawnChangeEvent> for SpawnChangeHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerSpawnChangeEvent,
    ) -> PluginFuture<'a, ()> {
        Box::pin(async move {
            if !event.forced && runtime::lock().r#match.is_some() {
                event.set_cancelled(true);
            }
        })
    }
}

struct BedEnterHandler;
impl EventHandler<PlayerBedEnterEvent> for BedEnterHandler {
    fn handle_blocking<'a>(
        &'a self,
        _server: &'a Arc<Server>,
        event: &'a mut PlayerBedEnterEvent,
    ) -> PluginFuture<'a, ()> {
        Box::pin(async move {
            if runtime::lock().r#match.is_some() {
                event.set_cancelled(true);
            }
        })
    }
}

/// Vanilla bed and straw bed names all end in `_bed`.
#[must_use]
pub fn is_bed_block(block: &Block) -> bool {
    block.name.ends_with("_bed") || block.name == "bed"
}

/// Hypixel: never sleep or set spawn. Sneak + an item still places against the bed.
#[must_use]
pub fn should_cancel_bed_use(sneaking: bool, main_empty: bool, off_empty: bool) -> bool {
    !(sneaking && (!main_empty || !off_empty))
}

pub fn pos3(pos: BlockPos) -> (i32, i32, i32) {
    (pos.0.x, pos.0.y, pos.0.z)
}

pub fn player_id(uuid: uuid::Uuid) -> PlayerId {
    PlayerId(uuid)
}

pub const fn format_buy(result: BuyResult) -> &'static str {
    match result {
        BuyResult::Bought => "Purchased",
        BuyResult::AlreadyOwned => "Already owned",
        BuyResult::CannotAfford { .. } => "Not enough resources",
    }
}

pub const fn format_upgrade(result: UpgradeBuy) -> &'static str {
    match result {
        UpgradeBuy::Bought => "Upgrade purchased",
        UpgradeBuy::AlreadyMax => "Already maxed",
        UpgradeBuy::CannotAfford { .. } => "Not enough diamonds",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bed_right_click_does_not_set_respawn() {
        assert!(is_bed_block(&Block::RED_BED));
        assert!(is_bed_block(&Block::BLUE_BED));
        assert!(is_bed_block(&Block::WHITE_BED));
        assert!(!is_bed_block(&Block::WHITE_WOOL));
        // Unsneaking, empty hands or holding wool: vanilla would set spawn. Cancel it.
        assert!(should_cancel_bed_use(false, true, true));
        assert!(should_cancel_bed_use(false, false, true));
        assert!(should_cancel_bed_use(true, true, true));
        // Sneak + a block in either hand: place against the bed, do not use it.
        assert!(!should_cancel_bed_use(true, false, true));
        assert!(!should_cancel_bed_use(true, true, false));
        // Unforced spawn change is the bed/anchor path; island respawn is forced.
        assert!(should_cancel_bed_use(false, true, true));
    }
}
