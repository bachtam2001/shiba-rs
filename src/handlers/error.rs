use std::pin::Pin;

use poise::{CreateReply, FrameworkError};
use serenity::all::{CreateAllowedMentions, CreateEmbed};

use crate::models::{data::Data, error::CommandError};

pub fn on_error<'a>(
    error: FrameworkError<'a, Data, CommandError>,
) -> Pin<Box<dyn Future<Output = ()> + Send + 'a>> {
    Box::pin(async move {
        if let Err(err) = handle_error(error).await {
            tracing::error!(error = ?err, "error occurred while handling error");
        }
    })
}

async fn handle_error(
    error: FrameworkError<'_, Data, CommandError>,
) -> Result<(), serenity::Error> {
    match error {
        FrameworkError::Setup { error, .. } => {
            tracing::error!(?error, "failed to setup user data");
        }
        FrameworkError::EventHandler { error, event, .. } => {
            tracing::error!(?error, ?event, "failed to handle event")
        }
        FrameworkError::Command { ctx, error, .. } => {
            let command = ctx.invocation_string();
            if crate::shiba::admin::should_log(&ctx.command().name) {
                let user = ctx.author().id;
                tracing::error!(?error, command, %user, "error occurred in command");
            } else {
                // A confession never names its author, not even in the log file.
                tracing::error!(?error, "error occurred in a confession");
            }

            let mentions = CreateAllowedMentions::new()
                .everyone(false)
                .all_roles(false)
                .all_users(false);

            let resp = CreateEmbed::new()
                .title("Lỗi nội bộ")
                .color((255, 0, 0))
                .field("Lý do", error.reason(), false)
                .description(error.to_string());

            ctx.send(
                CreateReply::default()
                    .embed(resp)
                    .allowed_mentions(mentions),
            )
            .await?;
        }
        FrameworkError::SubcommandRequired { ctx } => {
            let subcommands = ctx
                .command()
                .subcommands
                .iter()
                .map(|s| s.name.as_str())
                .collect::<Vec<_>>();
            let response = format!(
                "Phải chọn một trong mấy lệnh con này: {}",
                subcommands.join(", ")
            );
            ctx.send(CreateReply::default().content(response).ephemeral(true))
                .await?;
        }
        FrameworkError::CommandPanic { ctx, payload, .. } => {
            tracing::error!(payload, "command panic");
            // Not showing the payload to the user because it may contain sensitive info
            let embed = CreateEmbed::default()
                .title("Lỗi nội bộ")
                .color((255, 0, 0))
                .field("Loại", "panic", false)
                .description("panic trong lúc chạy lệnh");

            ctx.send(CreateReply::default().embed(embed).ephemeral(true))
                .await?;
        }
        FrameworkError::ArgumentParse {
            ctx, input, error, ..
        } => {
            let mut resp = CreateEmbed::new()
                .title("Nhập sai rồi")
                .description(error.to_string())
                .color((255, 0, 0));
            if let Some(input) = input {
                resp = resp.field("Bạn vừa nhập", input, false);
            }

            let mentions = CreateAllowedMentions::new()
                .everyone(false)
                .all_roles(false)
                .all_users(false);

            ctx.send(
                CreateReply::default()
                    .embed(resp)
                    .allowed_mentions(mentions),
            )
            .await?;
        }
        FrameworkError::CommandStructureMismatch {
            ctx, description, ..
        } => {
            tracing::error!(
                command = ctx.command.name,
                description,
                "failed to deserialize interaction arguments",
            );
        }
        FrameworkError::CommandCheckFailed { ctx, error, .. } => {
            tracing::error!(
                ?error,
                command = ctx.invoked_command_name(),
                "command check failed",
            );
        }
        FrameworkError::CooldownHit {
            remaining_cooldown,
            ctx,
            ..
        } => {
            let resp = CreateEmbed::new()
                .title("Chạy nhanh quá đó")
                .description("đợi một chút rồi chạy lại")
                .color((255, 0, 0))
                .field(
                    "Còn lại",
                    format!("{} giây", remaining_cooldown.as_secs()),
                    false,
                );

            ctx.send(CreateReply::default().embed(resp).ephemeral(true))
                .await?;
        }
        FrameworkError::MissingBotPermissions {
            missing_permissions,
            ctx,
            ..
        } => {
            let resp = CreateEmbed::new()
                .title("Thiếu quyền")
                .description("Shiba đang thiếu quyền để chạy lệnh này")
                .field("Quyền", missing_permissions.to_string(), false)
                .color((255, 0, 0));
            ctx.send(CreateReply::default().embed(resp).ephemeral(true))
                .await?;
        }
        FrameworkError::MissingUserPermissions {
            missing_permissions,
            ctx,
            ..
        } => {
            let mut resp = CreateEmbed::new()
                .title("Thiếu quyền")
                .description(
                    "Tưởng rằng lệnh sẽ được thực thi sao??? Không! Đây là Dio \
                     <:jco:781338022078840832>",
                )
                .color((255, 0, 0));

            if let Some(perm) = missing_permissions {
                resp = resp.field("Quyền", perm.to_string(), false);
            }

            ctx.send(CreateReply::default().embed(resp).ephemeral(true))
                .await?;
        }
        FrameworkError::NotAnOwner { ctx, .. } => {
            let response = "Chỉ chủ bot mới chạy được lệnh này";
            ctx.send(CreateReply::default().content(response).ephemeral(true))
                .await?;
        }
        FrameworkError::GuildOnly { ctx, .. } => {
            let response = "Lệnh này không dùng được trong DM đâu.";
            ctx.send(CreateReply::default().content(response).ephemeral(true))
                .await?;
        }
        FrameworkError::DmOnly { ctx, .. } => {
            let response = "Lệnh này không dùng được ngoài DM đâu.";
            ctx.send(CreateReply::default().content(response).ephemeral(true))
                .await?;
        }
        FrameworkError::NsfwOnly { ctx, .. } => {
            let response = "Lệnh này không dùng được ngoài kênh NSFW đâu.";
            ctx.send(CreateReply::default().content(response).ephemeral(true))
                .await?;
        }
        // these two error occurs only when someone try to call prefix command
        // ignore them since we don't use prefix commands
        FrameworkError::DynamicPrefix { msg, .. } => {
            tracing::debug!(?msg, "ignore unknown command");
        }
        FrameworkError::UnknownCommand { msg, .. } => {
            tracing::debug!(?msg, "ignore unknown command");
        }

        FrameworkError::UnknownInteraction { interaction, .. } => {
            tracing::warn!(?interaction, "received unknown interaction");
        }
        FrameworkError::NonCommandMessage { error, .. } => {
            tracing::warn!(?error, "error in non-command message handler");
        }
        FrameworkError::__NonExhaustive(unreachable) => match unreachable {},
    }
    Ok(())
}
