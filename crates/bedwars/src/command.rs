//! `/bw start|stop|map|bots|team|status|edit|save`

use pumpkin_core::command::argument_builder::{ArgumentBuilder, argument, command, literal};
use pumpkin_core::command::argument_types::core::integer::IntegerArgumentType;
use pumpkin_core::command::argument_types::core::string::StringArgumentType;
use pumpkin_core::command::context::command_context::CommandContext;
use pumpkin_core::command::node::dispatcher::CommandDispatcher;
use pumpkin_core::command::node::{CommandExecutor, CommandExecutorResult};
use pumpkin_util::permission::{Permission, PermissionDefault, PermissionManager};
use pumpkin_util::text::TextComponent;
use pumpkin_util::text::color::NamedColor;

use crate::config::{BotDifficulty, BotFillMode};
use crate::runtime;
use crate::team::TeamColor;

const NAME: &str = "bw";
const DESC: &str = "Bedwars 4v4v4v4 match controls.";
const PERM: &str = "bedwars:command.bw";

struct StartExecutor;
impl CommandExecutor for StartExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let msg = runtime::lock().start();
        feedback(context, &msg, NamedColor::Gold);
        Ok(1)
    }
}

struct StopExecutor;
impl CommandExecutor for StopExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let msg = runtime::lock().stop();
        feedback(context, &msg, NamedColor::Red);
        Ok(1)
    }
}

struct StatusExecutor;
impl CommandExecutor for StatusExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let msg = runtime::lock().status();
        feedback(context, &msg, NamedColor::Aqua);
        Ok(1)
    }
}

struct MapExecutor;
impl CommandExecutor for MapExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, "name")?;
        let msg = runtime::lock().set_map(&name);
        feedback(context, &msg, NamedColor::Gold);
        Ok(1)
    }
}

struct BotsFillExecutor;
impl CommandExecutor for BotsFillExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let diff = StringArgumentType::get(context, "difficulty")
            .ok()
            .and_then(BotDifficulty::parse)
            .unwrap_or(BotDifficulty::Normal);
        let msg = runtime::lock().set_bots(BotFillMode::Fill, 16, diff);
        feedback(context, &msg, NamedColor::Gold);
        Ok(1)
    }
}

struct BotsCountExecutor;
impl CommandExecutor for BotsCountExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let count = IntegerArgumentType::get(context, "count")?;
        let diff = StringArgumentType::get(context, "difficulty")
            .ok()
            .and_then(BotDifficulty::parse)
            .unwrap_or(BotDifficulty::Normal);
        let msg = runtime::lock().set_bots(BotFillMode::Count, count as u8, diff);
        feedback(context, &msg, NamedColor::Gold);
        Ok(1)
    }
}

struct EditExecutor;
impl CommandExecutor for EditExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let msg = runtime::lock().begin_edit();
        feedback(context, &msg, NamedColor::Gold);
        Ok(1)
    }
}

struct SaveExecutor;
impl CommandExecutor for SaveExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let msg = runtime::lock().save_edit();
        feedback(context, &msg, NamedColor::Green);
        Ok(1)
    }
}

struct CancelEditExecutor;
impl CommandExecutor for CancelEditExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let msg = runtime::lock().cancel_edit();
        feedback(context, &msg, NamedColor::Yellow);
        Ok(1)
    }
}

struct TeamExecutor;
impl CommandExecutor for TeamExecutor {
    fn execute(&self, context: &CommandContext) -> CommandExecutorResult {
        let name = StringArgumentType::get(context, "color")?;
        let Some(player) = context.as_player() else {
            feedback(context, "Only players can join a team", NamedColor::Red);
            return Ok(0);
        };
        let Some(team) = TeamColor::parse(&name) else {
            feedback(context, "Use red, blue, green, or yellow", NamedColor::Red);
            return Ok(0);
        };
        let msg = runtime::lock().join_team(player.gameprofile.id, team, &player.gameprofile.name);
        feedback(context, &msg, NamedColor::Gold);
        Ok(1)
    }
}

fn feedback(context: &CommandContext, msg: &str, color: NamedColor) {
    context.source.send_feedback(
        TextComponent::text(msg.to_string()).color_named(color),
        false,
    );
}

pub fn register(dispatcher: &mut CommandDispatcher, permissions: &PermissionManager) {
    permissions.register_permission_or_panic(Permission::new(PERM, DESC, PermissionDefault::Allow));
    dispatcher.register(
        command(NAME, DESC)
            .requires(PERM)
            .executes(StatusExecutor)
            .then(literal("start").executes(StartExecutor))
            .then(literal("stop").executes(StopExecutor))
            .then(literal("status").executes(StatusExecutor))
            .then(
                literal("map")
                    .then(argument("name", StringArgumentType::SingleWord).executes(MapExecutor)),
            )
            .then(
                literal("bots")
                    .then(
                        literal("fill").executes(BotsFillExecutor).then(
                            argument("difficulty", StringArgumentType::SingleWord)
                                .executes(BotsFillExecutor),
                        ),
                    )
                    .then(
                        argument("count", IntegerArgumentType::new(0, 16))
                            .executes(BotsCountExecutor)
                            .then(
                                argument("difficulty", StringArgumentType::SingleWord)
                                    .executes(BotsCountExecutor),
                            ),
                    ),
            )
            .then(
                literal("team")
                    .then(argument("color", StringArgumentType::SingleWord).executes(TeamExecutor)),
            )
            .then(
                literal("edit")
                    .executes(EditExecutor)
                    .then(literal("save").executes(SaveExecutor))
                    .then(literal("cancel").executes(CancelEditExecutor)),
            )
            .then(literal("save").executes(SaveExecutor)),
    );
}
