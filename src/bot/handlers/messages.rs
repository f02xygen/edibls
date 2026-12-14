use teloxide::prelude::*;
use teloxide::types::{ParseMode, ReplyParameters};

use crate::bot::handlers::commands::{handle_command, CommandAction};
use crate::bot::handlers::replies::{handle_reply, ReplyAction};
use crate::bot::handlers::search::{
    handle_pornhub_search, handle_soundcloud_search, handle_yandex_search, handle_youtube_search,
};
use crate::bot::views::build_quality_selection_keyboard;
use crate::context::AppContext;
use crate::parsing::{
    extract_all_urls, extract_ph_search_query, extract_sc_search_query, extract_search_query,
    extract_speed_modifier, extract_time_range, extract_url, extract_yt_search_query,
    is_audio_request, parse_media_modifiers,
};
use crate::pipeline::{process_and_send_media, MediaPipelineOptions};
use crate::settings::{DefaultSearchProvider, QualityPreference};

pub async fn handle_message(ctx: &AppContext, msg: Message) -> ResponseResult<()> {
    let bot = &ctx.bot;
    let config = &ctx.config;
    let cache = &ctx.cache;
    let settings = &ctx.settings;

    let user_id = match &msg.from {
        Some(user) => user.id,
        None => return Ok(()),
    };

    if let Some(text) = msg.text().or_else(|| msg.caption()) {
        let trimmed = text.trim();

        // 1. Try commands (/start, /help, /settings, etc.)
        match handle_command(ctx, msg.chat.id, msg.id, user_id, trimmed).await? {
            CommandAction::Handled => return Ok(()),
            CommandAction::NotACommand => {}
        }

        // 2. Try reply-to-media actions (timecodes, speed, #audio, subway)
        if let Some(reply) = msg.reply_to_message() {
            match handle_reply(ctx, msg.chat.id, msg.id, user_id, reply, trimmed).await? {
                ReplyAction::Handled => return Ok(()),
                ReplyAction::NotHandled => {}
            }
        }

        // 3. Search commands with explicit query (/yt, /sc, /ph)
        if let Some(query) = extract_yt_search_query(trimmed) {
            handle_youtube_search(ctx, msg.chat.id, Some(msg.id), None, query).await?;
            return Ok(());
        }

        if let Some(query) = extract_sc_search_query(trimmed) {
            handle_soundcloud_search(ctx, msg.chat.id, Some(msg.id), None, user_id, query).await?;
            return Ok(());
        }

        if let Some(query) = extract_ph_search_query(trimmed) {
            handle_pornhub_search(ctx, msg.chat.id, Some(msg.id), query).await?;
            return Ok(());
        }

        // 4. Multiple URLs in a single message
        let all_urls = extract_all_urls(trimmed);
        if all_urls.len() > 1 {
            let user_settings = settings.get(user_id);
            let with_subway = trimmed.contains("#subway");
            let speed = extract_speed_modifier(trimmed)
                .or_else(|| user_settings.default_speed.to_f32());
            for url in all_urls {
                let (clean_url, tr_frag, speed_frag, subway_frag) = parse_media_modifiers(url);
                let mut opts = MediaPipelineOptions::from_settings(&clean_url, &user_settings);
                opts.audio_only = is_audio_request(&clean_url, trimmed, user_settings.audio_only);
                opts.time_range = tr_frag;
                opts.speed = speed.or(speed_frag);
                opts.with_subway = with_subway || subway_frag;
                let _ = process_and_send_media(ctx, msg.chat.id, Some(msg.id), user_id, opts).await;
            }
            return Ok(());
        }

        // 5. Single URL
        if let Some(url) = all_urls.first().copied().or_else(|| extract_url(trimmed)) {
            let (clean_url, tr_frag, speed_frag, subway_frag) = parse_media_modifiers(url);
            let time_range = extract_time_range(trimmed).or(tr_frag);

            if let Some(ref tr) = time_range {
                let duration_secs = tr.end_secs.saturating_sub(tr.start_secs);
                if duration_secs > config.max_duration_secs {
                    bot.send_message(
                        msg.chat.id,
                        format!(
                            "Длительность выбранного отрезка ({duration_secs} сек.) превышает лимит в {} сек.",
                            config.max_duration_secs
                        ),
                    )
                    .reply_parameters(ReplyParameters::new(msg.id))
                    .await?;
                    return Ok(());
                }
            }

            let user_settings = settings.get(user_id);
            let speed = extract_speed_modifier(trimmed)
                .or(speed_frag)
                .or_else(|| user_settings.default_speed.to_f32());
            let audio_only = is_audio_request(&clean_url, trimmed, user_settings.audio_only);
            let with_subway = trimmed.contains("#subway") || subway_frag;

            // If user prefers manual quality selection and it is not an audio request, Subway, Yandex Music, a clip, or speed
            if !audio_only
                && !with_subway
                && time_range.is_none()
                && speed.is_none()
                && user_settings.quality == QualityPreference::AskEveryTime
                && !crate::providers::yandex::is_yandex_music_url(&clean_url)
            {
                let url_id = cache.register_url(&clean_url);
                bot.send_message(msg.chat.id, "Выбери желаемое качество для этого видео:")
                    .reply_markup(build_quality_selection_keyboard(url_id))
                    .reply_parameters(ReplyParameters::new(msg.id))
                    .await?;
            } else {
                let mut opts = MediaPipelineOptions::from_settings(clean_url, &user_settings);
                opts.audio_only = audio_only;
                opts.time_range = time_range;
                opts.speed = speed;
                opts.with_subway = with_subway;
                process_and_send_media(ctx, msg.chat.id, Some(msg.id), user_id, opts).await?;
            }
            return Ok(());
        } else if let Some(query) = extract_search_query(trimmed, msg.chat.is_private()) {
            // 6. Generic text search
            let is_explicit_ym = trimmed.starts_with("/ym")
                || trimmed.starts_with("/audio")
                || trimmed.starts_with("/mp3")
                || trimmed.starts_with("/search");
            let user_settings = settings.get(user_id);
            if is_explicit_ym {
                handle_yandex_search(ctx, msg.chat.id, Some(msg.id), None, user_id, query).await?;
            } else {
                match user_settings.default_search {
                    DefaultSearchProvider::Yandex => {
                        handle_yandex_search(ctx, msg.chat.id, Some(msg.id), None, user_id, query)
                            .await?;
                    }
                    DefaultSearchProvider::SoundCloud => {
                        handle_soundcloud_search(
                            ctx,
                            msg.chat.id,
                            Some(msg.id),
                            None,
                            user_id,
                            query,
                        )
                        .await?;
                    }
                    DefaultSearchProvider::YouTube => {
                        handle_youtube_search(ctx, msg.chat.id, Some(msg.id), None, query).await?;
                    }
                }
            }
        } else if msg.chat.is_private() {
            // Only send fallback hint in private chats so the bot stays quiet in group chats
            bot.send_message(
                msg.chat.id,
                "Отправь ссылку на видео/аудио, используй <code>/yt &lt;запрос&gt;</code> для поиска на YouTube, <code>/sc &lt;запрос&gt;</code> для SoundCloud, <code>/ym &lt;запрос&gt;</code> для Яндекс Музыки, или <code>/ph &lt;запрос&gt;</code> для Pornhub.",
            )
            .parse_mode(ParseMode::Html)
            .reply_parameters(ReplyParameters::new(msg.id))
            .await?;
        }
    }
    Ok(())
}
