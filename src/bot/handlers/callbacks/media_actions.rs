use teloxide::prelude::*;
use teloxide::types::{ParseMode, ReplyParameters};

use crate::bot::callback::CallbackAction;
use crate::bot::handlers::replies::extract_source_media_recursive;
use crate::bot::views::*;
use crate::context::AppContext;
use crate::media::SourceMedia;
use crate::parsing::{is_audio_request, parse_media_modifiers, TimeRange};
use crate::pipeline::{process_and_send_media, MediaPipelineOptions};
use crate::providers::youtube::fetch_youtube_chapters;

pub async fn handle_media_action(
    ctx: &AppContext,
    q: CallbackQuery,
    action: CallbackAction,
) -> ResponseResult<()> {
    let bot = &ctx.bot;
    let cache = &ctx.cache;
    let settings = &ctx.settings;

    match action {
        CallbackAction::Subway { url_id } => {
            let Some(raw_url) = cache.resolve_url(url_id) else {
                bot.answer_callback_query(q.id)
                    .text("Ссылка устарела, отправь её заново")
                    .await?;
                return Ok(());
            };

            let (url, _tr, _spd, existing_subway) = parse_media_modifiers(&raw_url);
            if existing_subway {
                bot.answer_callback_query(q.id)
                    .text("Subway Surfers уже добавлен к этому видео")
                    .await?;
                return Ok(());
            }

            let _ = bot
                .answer_callback_query(q.id.clone())
                .text("🛹 Добавляю Subway Surfers...")
                .await;

            if let Some(msg) = q.regular_message() {
                let source_media = extract_source_media_recursive(msg);
                let user_settings = settings.get(q.from.id);
                let mut opts = MediaPipelineOptions::from_settings(url, &user_settings);
                opts.audio_only = false;
                opts.speed = None;
                opts.with_subway = true;
                opts.source_media = source_media;
                process_and_send_media(ctx, msg.chat.id, Some(msg.id), q.from.id, opts).await?;
            }
        }
        CallbackAction::SpeedMenu { url_id, is_audio } => {
            let _ = bot.answer_callback_query(q.id.clone()).await;
            if let Some(msg) = q.regular_message() {
                let kb = build_speed_selection_keyboard(url_id, is_audio);
                let _ = bot
                    .edit_message_reply_markup(msg.chat.id, msg.id)
                    .reply_markup(kb)
                    .await;
            }
        }
        CallbackAction::SpeedBack { url_id, is_audio } => {
            let _ = bot.answer_callback_query(q.id.clone()).await;
            if let Some(msg) = q.regular_message() {
                if is_audio {
                    let kb = build_audio_action_buttons(url_id);
                    let _ = bot
                        .edit_message_reply_markup(msg.chat.id, msg.id)
                        .reply_markup(kb)
                        .await;
                } else if let Some(raw_url) = cache.resolve_url(url_id) {
                    let (url, _tr, _spd, with_subway) = parse_media_modifiers(&raw_url);
                    let is_yt = url.contains("youtube.com") || url.contains("youtu.be");
                    let kb = build_video_action_buttons(url_id, is_yt, with_subway);
                    let _ = bot
                        .edit_message_reply_markup(msg.chat.id, msg.id)
                        .reply_markup(kb)
                        .await;
                }
            }
        }
        CallbackAction::SpeedApply {
            url_id,
            speed,
            is_audio,
        } => {
            let Some(raw_url) = cache.resolve_url(url_id) else {
                bot.answer_callback_query(q.id)
                    .text("Ссылка устарела, отправь её заново")
                    .await?;
                return Ok(());
            };

            let (url, _tr, _spd, existing_subway) = parse_media_modifiers(&raw_url);
            let _ = bot
                .answer_callback_query(q.id.clone())
                .text(format!("⚡ Меняю скорость на {speed}x..."))
                .await;

            if let Some(msg) = q.regular_message() {
                let source_media = extract_source_media_recursive(msg);
                let audio_only = is_audio
                    || matches!(source_media, Some(SourceMedia::Audio(_)))
                    || is_audio_request(&url, &raw_url, false);

                let user_settings = settings.get(q.from.id);
                let mut opts = MediaPipelineOptions::from_settings(url, &user_settings);
                opts.audio_only = audio_only;
                opts.speed = Some(speed);
                opts.source_media = source_media;
                opts.has_existing_subway = existing_subway;
                process_and_send_media(ctx, msg.chat.id, Some(msg.id), q.from.id, opts).await?;
            }
        }
        CallbackAction::ClipPrompt { url_id: _ } => {
            let _ = bot.answer_callback_query(q.id.clone()).await;
            if let Some(msg) = q.regular_message() {
                bot.send_message(
                    msg.chat.id,
                    "✂️ Чтобы обрезать этот файл, ответь (Reply) на него с нужным таймкодом, например:\n<code>00:10-00:30</code> или <code>15-45</code>",
                )
                .parse_mode(ParseMode::Html)
                .reply_parameters(ReplyParameters::new(msg.id))
                .await?;
            }
        }
        CallbackAction::ChaptersMenu { url_id } => {
            let Some(url) = cache.resolve_url(url_id) else {
                bot.answer_callback_query(q.id)
                    .text("Ссылка устарела, отправь её заново")
                    .await?;
                return Ok(());
            };

            let chapters = match ctx.search_cache.get_yt_chapters(url_id) {
                Some(c) => c,
                None => {
                    let _ = bot
                        .answer_callback_query(q.id.clone())
                        .text("⏳ Загружаю список глав...")
                        .await;
                    let fetched = fetch_youtube_chapters(&url).await.unwrap_or_default();
                    ctx.search_cache.store_yt_chapters(url_id, fetched.clone());
                    fetched
                }
            };

            if chapters.is_empty() {
                bot.answer_callback_query(q.id)
                    .text("У этого видео нет глав (таймкодов).")
                    .await?;
                return Ok(());
            }

            let _ = bot.answer_callback_query(q.id.clone()).await;

            if let Some(msg) = q.regular_message() {
                let kb = build_chapters_keyboard(url_id, &chapters, 0);
                let total = chapters.len();
                let text = format!("📑 <b>Главы видео</b> ({total} шт.):\n\nВыбери главу, чтобы скачать нужный фрагмент:");
                bot.send_message(msg.chat.id, text)
                    .parse_mode(ParseMode::Html)
                    .reply_markup(kb)
                    .reply_parameters(ReplyParameters::new(msg.id))
                    .await?;
            }
        }
        CallbackAction::ChaptersPage { url_id, page } => {
            if let Some(chapters) = ctx.search_cache.get_yt_chapters(url_id) {
                let _ = bot.answer_callback_query(q.id.clone()).await;
                if let Some(msg) = q.regular_message() {
                    let kb = build_chapters_keyboard(url_id, &chapters, page);
                    let _ = bot
                        .edit_message_reply_markup(msg.chat.id, msg.id)
                        .reply_markup(kb)
                        .await;
                }
            }
        }
        CallbackAction::ChaptersGet {
            url_id,
            chapter_idx,
        } => {
            let Some(url) = cache.resolve_url(url_id) else {
                bot.answer_callback_query(q.id).text("Ссылка устарела").await?;
                return Ok(());
            };
            let Some(chapters) = ctx.search_cache.get_yt_chapters(url_id) else {
                bot.answer_callback_query(q.id)
                    .text("Список глав устарел")
                    .await?;
                return Ok(());
            };

            if let Some(ch) = chapters.get(chapter_idx) {
                let _ = bot
                    .answer_callback_query(q.id.clone())
                    .text(format!("Скачиваю главу: {}", ch.title))
                    .await;

                if let Some(msg) = q.regular_message() {
                    let user_settings = settings.get(q.from.id);
                    let tr = TimeRange {
                        start_secs: ch.start_secs,
                        end_secs: ch.end_secs,
                        raw_label: ch.title.clone(),
                    };
                    let (clean_url, _ch_tr, spd, sw) = parse_media_modifiers(&url);
                    let mut opts = MediaPipelineOptions::from_settings(clean_url, &user_settings);
                    opts.audio_only = false;
                    opts.time_range = Some(tr);
                    opts.speed = spd;
                    opts.with_subway = sw;
                    process_and_send_media(ctx, msg.chat.id, Some(msg.id), q.from.id, opts).await?;
                }
            }
        }
        CallbackAction::ExtractAudio { url_id } => {
            let Some(raw_url) = cache.resolve_url(url_id) else {
                bot.answer_callback_query(q.id)
                    .text("Ссылка устарела, отправь её заново")
                    .await?;
                return Ok(());
            };

            let (url, tr, spd, _) = parse_media_modifiers(&raw_url);
            let _ = bot
                .answer_callback_query(q.id.clone())
                .text("🎵 Извлекаю аудио...")
                .await;

            if let Some(msg) = q.regular_message() {
                let _ = bot.edit_message_reply_markup(msg.chat.id, msg.id).await;
                let source_media = extract_source_media_recursive(msg);
                let user_settings = settings.get(q.from.id);
                let mut opts = MediaPipelineOptions::from_settings(url, &user_settings);
                opts.audio_only = true;
                opts.time_range = if source_media.is_some() { None } else { tr };
                opts.speed = if source_media.is_some() { None } else { spd };
                opts.source_media = source_media;
                process_and_send_media(ctx, msg.chat.id, Some(msg.id), q.from.id, opts).await?;
            }
        }
        CallbackAction::QualitySelect { height, url_id } => {
            let Some(url) = cache.resolve_url(url_id) else {
                bot.answer_callback_query(q.id)
                    .text("Ссылка устарела, отправь её заново")
                    .await?;
                return Ok(());
            };

            let _ = bot
                .answer_callback_query(q.id.clone())
                .text(format!("Скачиваю в {height}p..."))
                .await;

            if let Some(msg) = q.regular_message() {
                let chat_id = msg.chat.id;
                let reply_to = msg.reply_to_message().map(|m| m.id);
                let _ = bot.delete_message(chat_id, msg.id).await;

                let user_settings = settings.get(q.from.id);
                let (clean_url, tr, spd, sw) = parse_media_modifiers(&url);
                let mut opts = MediaPipelineOptions::from_settings(clean_url, &user_settings);
                opts.audio_only = false;
                opts.max_height = Some(height);
                opts.time_range = tr;
                opts.speed = spd.or_else(|| user_settings.default_speed.to_f32());
                opts.with_subway = sw;
                process_and_send_media(ctx, chat_id, reply_to, q.from.id, opts).await?;
            }
        }
        _ => {}
    }

    Ok(())
}
