use teloxide::prelude::*;
use teloxide::types::ParseMode;

use crate::bot::callback::{CallbackAction, SearchProviderType};
use crate::bot::views::*;
use crate::context::AppContext;
use crate::pipeline::{process_and_send_media, MediaPipelineOptions};
use crate::settings::QualityPreference;

async fn handle_video_search_selection(
    ctx: &AppContext,
    q: CallbackQuery,
    url: String,
) -> ResponseResult<()> {
    let user_settings = ctx.settings.get(q.from.id);
    if let Some(msg) = q.regular_message() {
        let chat_id = msg.chat.id;
        let reply_to = msg.reply_to_message().map(|m| m.id);

        if user_settings.audio_only {
            let _ = ctx
                .bot
                .answer_callback_query(q.id.clone())
                .text("🎵 Скачиваю аудио...")
                .await;
            let _ = ctx.bot.delete_message(chat_id, msg.id).await;
            let opts = MediaPipelineOptions::from_settings(url, &user_settings);
            process_and_send_media(ctx, chat_id, reply_to, q.from.id, opts).await?;
        } else if user_settings.quality == QualityPreference::AskEveryTime {
            let _ = ctx.bot.answer_callback_query(q.id.clone()).await;
            let url_id = ctx.cache.register_url(&url);
            let _ = ctx
                .bot
                .edit_message_text(chat_id, msg.id, "Выбери желаемое качество для этого видео:")
                .reply_markup(build_quality_selection_keyboard(url_id))
                .await;
        } else {
            let _ = ctx
                .bot
                .answer_callback_query(q.id.clone())
                .text("Скачиваю выбранное видео...")
                .await;
            let _ = ctx.bot.delete_message(chat_id, msg.id).await;
            let opts = MediaPipelineOptions::from_settings(url, &user_settings);
            process_and_send_media(ctx, chat_id, reply_to, q.from.id, opts).await?;
        }
    }
    Ok(())
}

pub async fn handle_search_action(
    ctx: &AppContext,
    q: CallbackQuery,
    action: CallbackAction,
) -> ResponseResult<()> {
    let bot = &ctx.bot;
    let search_cache = &ctx.search_cache;

    match action {
        CallbackAction::SwitchSearch { target, search_id } => {
            let Some(query) = search_cache.get_search_query(search_id) else {
                let _ = bot
                    .answer_callback_query(q.id)
                    .text("Поисковый запрос устарел, выполните поиск заново.")
                    .await;
                return Ok(());
            };

            let _ = bot.answer_callback_query(q.id.clone()).await;

            if let Some(msg) = q.regular_message() {
                let chat_id = msg.chat.id;
                let reply_to = msg.reply_to_message().map(|m| m.id);
                let existing_msg_id = Some(msg.id);

                match target {
                    SearchProviderType::Yandex => {
                        crate::bot::handle_yandex_search(
                            ctx,
                            chat_id,
                            reply_to,
                            existing_msg_id,
                            q.from.id,
                            &query,
                        )
                        .await?;
                    }
                    SearchProviderType::SoundCloud => {
                        crate::bot::handle_soundcloud_search(
                            ctx,
                            chat_id,
                            reply_to,
                            existing_msg_id,
                            q.from.id,
                            &query,
                        )
                        .await?;
                    }
                    SearchProviderType::YouTube => {
                        crate::bot::handle_youtube_search(
                            ctx,
                            chat_id,
                            reply_to,
                            existing_msg_id,
                            &query,
                        )
                        .await?;
                    }
                    SearchProviderType::Pornhub => {
                        crate::bot::handle_pornhub_search(ctx, chat_id, reply_to, &query).await?;
                    }
                }
            }
        }
        CallbackAction::SearchCancel(_) => {
            let _ = bot.answer_callback_query(q.id.clone()).await;
            if let Some(msg) = q.regular_message() {
                let _ = bot.delete_message(msg.chat.id, msg.id).await;
            }
        }
        CallbackAction::SearchPage {
            provider,
            search_id,
            page,
        } => {
            let page_data = match provider {
                SearchProviderType::Pornhub => search_cache.get_ph_search(search_id).map(|(query, videos)| {
                    let total_pages = ((videos.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE).max(1);
                    (
                        format_ph_search_text(&query, page, total_pages),
                        build_ph_selection_keyboard(search_id, &videos, page),
                        false,
                    )
                }),
                SearchProviderType::Yandex => search_cache.get_ym_search(search_id).map(|(query, tracks)| {
                    let total_pages = ((tracks.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE).max(1);
                    (
                        format_ym_search_text(&query, page, total_pages),
                        build_track_selection_keyboard(search_id, &tracks, page),
                        true,
                    )
                }),
                SearchProviderType::YouTube => search_cache.get_yt_search(search_id).map(|(query, videos)| {
                    let total_pages = ((videos.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE).max(1);
                    (
                        format_yt_search_text(&query, page, total_pages),
                        build_yt_selection_keyboard(search_id, &videos, page),
                        false,
                    )
                }),
                SearchProviderType::SoundCloud => search_cache.get_sc_search(search_id).map(|(query, tracks)| {
                    let total_pages = ((tracks.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE).max(1);
                    (
                        format_sc_search_text(&query, page, total_pages),
                        build_sc_selection_keyboard(search_id, &tracks, page),
                        false,
                    )
                }),
            };

            if let Some((text, keyboard, is_html)) = page_data {
                if let Some(msg) = q.regular_message() {
                    let mut req = bot.edit_message_text(msg.chat.id, msg.id, text);
                    if is_html {
                        req = req.parse_mode(ParseMode::Html);
                    }
                    let _ = req.reply_markup(keyboard).await;
                }
                let _ = bot.answer_callback_query(q.id.clone()).await;
            }
        }
        CallbackAction::SearchNoop {
            provider,
            search_id,
            page,
        } => {
            let total_pages = match provider {
                SearchProviderType::Pornhub => search_cache
                    .get_ph_search(search_id)
                    .map(|(_, v)| (v.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE),
                SearchProviderType::Yandex => search_cache
                    .get_ym_search(search_id)
                    .map(|(_, t)| (t.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE),
                SearchProviderType::YouTube => search_cache
                    .get_yt_search(search_id)
                    .map(|(_, v)| (v.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE),
                SearchProviderType::SoundCloud => search_cache
                    .get_sc_search(search_id)
                    .map(|(_, t)| (t.len() + SEARCH_PAGE_SIZE - 1) / SEARCH_PAGE_SIZE),
            }
            .unwrap_or(1)
            .max(1);

            let _ = bot
                .answer_callback_query(q.id.clone())
                .text(format!("Страница {} из {}", page + 1, total_pages))
                .await;
        }
        CallbackAction::SearchSelectPh { viewkey } => {
            let url = format!("https://www.pornhub.com/view_video.php?viewkey={viewkey}");
            handle_video_search_selection(ctx, q, url).await?;
        }
        CallbackAction::SearchSelectYt { video_id } => {
            let url = format!("https://www.youtube.com/watch?v={video_id}");
            handle_video_search_selection(ctx, q, url).await?;
        }
        CallbackAction::SearchSelectYm { track_id } => {
            let _ = bot
                .answer_callback_query(q.id.clone())
                .text("Скачиваю выбранный трек...")
                .await;
            if let Some(msg) = q.regular_message() {
                let chat_id = msg.chat.id;
                let reply_to = msg.reply_to_message().map(|m| m.id);
                let _ = bot.delete_message(chat_id, msg.id).await;

                let url = format!("https://music.yandex.ru/track/{track_id}");
                let user_settings = ctx.settings.get(q.from.id);
                let mut opts = MediaPipelineOptions::from_settings(url, &user_settings);
                opts.audio_only = true;
                process_and_send_media(ctx, chat_id, reply_to, q.from.id, opts).await?;
            }
        }
        CallbackAction::SearchSelectSc {
            search_id,
            item_idx,
        } => {
            if let Some((_, tracks)) = search_cache.get_sc_search(search_id) {
                if let Some(track) = tracks.get(item_idx) {
                    let track_url = track.url.clone();
                    let _ = bot
                        .answer_callback_query(q.id.clone())
                        .text("Скачиваю трек с SoundCloud...")
                        .await;

                    if let Some(msg) = q.regular_message() {
                        let chat_id = msg.chat.id;
                        let reply_to = msg.reply_to_message().map(|m| m.id);
                        let _ = bot.delete_message(chat_id, msg.id).await;

                        let user_settings = ctx.settings.get(q.from.id);
                        let mut opts = MediaPipelineOptions::from_settings(track_url, &user_settings);
                        opts.audio_only = true;
                        process_and_send_media(ctx, chat_id, reply_to, q.from.id, opts).await?;
                    }
                    return Ok(());
                }
            }
            let _ = bot
                .answer_callback_query(q.id)
                .text("Трек устарел, выполни поиск заново")
                .await;
        }
        _ => {}
    }

    Ok(())
}
