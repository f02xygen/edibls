use teloxide::prelude::*;
use teloxide::types::UserId;

use crate::bot::callback::CallbackAction;
use crate::context::AppContext;

mod media_actions;
mod search;
mod settings;

pub async fn handle_callback_action(
    ctx: &AppContext,
    q: CallbackQuery,
    action: CallbackAction,
) -> ResponseResult<()> {
    match action {
        CallbackAction::CancelDownload { user_id } => {
            let caller_uid = q.from.id.0;
            if caller_uid != user_id {
                let _ = ctx
                    .bot
                    .answer_callback_query(q.id)
                    .text("Вы не можете отменить чужую загрузку.")
                    .await;
                return Ok(());
            }

            if ctx.queue.cancel_user_download(UserId(user_id)) {
                let _ = ctx
                    .bot
                    .answer_callback_query(q.id.clone())
                    .text("Загрузка отменяется...")
                    .await;
                if let Some(msg) = q.regular_message() {
                    let _ = ctx
                        .bot
                        .edit_message_text(msg.chat.id, msg.id, "❌ Загрузка отменена.")
                        .await;
                }
            } else {
                let _ = ctx
                    .bot
                    .answer_callback_query(q.id.clone())
                    .text("Загрузка уже завершена или не найдена.")
                    .await;
            }
        }
        CallbackAction::CloseSearch
        | CallbackAction::ChaptersClose
        | CallbackAction::SettingsClose
        | CallbackAction::QualityCancel => {
            let _ = ctx.bot.answer_callback_query(q.id.clone()).await;
            if let Some(msg) = q.regular_message() {
                let _ = ctx.bot.delete_message(msg.chat.id, msg.id).await;
            }
        }
        CallbackAction::Noop => {
            let _ = ctx.bot.answer_callback_query(q.id).await;
        }
        CallbackAction::SettingsToggle(toggle) => {
            settings::handle_settings_toggle(ctx, q, toggle).await?;
        }
        CallbackAction::Subway { .. }
        | CallbackAction::SpeedMenu { .. }
        | CallbackAction::SpeedBack { .. }
        | CallbackAction::SpeedApply { .. }
        | CallbackAction::ClipPrompt { .. }
        | CallbackAction::ChaptersMenu { .. }
        | CallbackAction::ChaptersPage { .. }
        | CallbackAction::ChaptersGet { .. }
        | CallbackAction::ExtractAudio { .. }
        | CallbackAction::QualitySelect { .. } => {
            media_actions::handle_media_action(ctx, q, action).await?;
        }
        CallbackAction::SwitchSearch { .. }
        | CallbackAction::SearchCancel(_)
        | CallbackAction::SearchPage { .. }
        | CallbackAction::SearchNoop { .. }
        | CallbackAction::SearchSelectPh { .. }
        | CallbackAction::SearchSelectYm { .. }
        | CallbackAction::SearchSelectYt { .. }
        | CallbackAction::SearchSelectSc { .. } => {
            search::handle_search_action(ctx, q, action).await?;
        }
        CallbackAction::Unknown(data) => {
            log::warn!("Unhandled callback query data: {}", data);
            let _ = ctx.bot.answer_callback_query(q.id).await;
        }
    }

    Ok(())
}
