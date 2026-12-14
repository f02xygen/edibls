use std::sync::atomic::AtomicU8;
use std::sync::Arc;
use teloxide::prelude::*;
use teloxide::types::{MessageId, ReplyParameters, UserId};

use crate::bot::views::build_cancel_download_keyboard;
use crate::context::AppContext;
use crate::media::{MediaOutput, SourceMedia};
use crate::parsing::TimeRange;
use crate::settings::{UserSettings, YandexQualityPreference};

mod acquire;
mod cache_fast_path;
mod progress;
mod sender;

#[derive(Debug, Clone)]
pub struct MediaPipelineOptions {
    pub url: String,
    pub audio_only: bool,
    pub max_height: Option<u16>,
    pub time_range: Option<TimeRange>,
    pub speed: Option<f32>,
    pub ym_quality: YandexQualityPreference,
    pub ym_uncensored: bool,
    pub send_as_document: bool,
    pub with_subway: bool,
    pub source_media: Option<SourceMedia>,
    pub has_existing_subway: bool,
}

impl MediaPipelineOptions {
    pub fn from_settings(url: impl Into<String>, settings: &UserSettings) -> Self {
        Self {
            url: url.into(),
            audio_only: settings.audio_only,
            max_height: None,
            time_range: None,
            speed: settings.default_speed.to_f32(),
            ym_quality: settings.ym_quality,
            ym_uncensored: settings.ym_uncensored,
            send_as_document: settings.send_as_document,
            with_subway: false,
            source_media: None,
            has_existing_subway: false,
        }
    }
}

pub async fn process_and_send_media(
    ctx: &AppContext,
    chat_id: ChatId,
    reply_to: Option<MessageId>,
    user_id: UserId,
    opts: MediaPipelineOptions,
) -> ResponseResult<()> {
    let is_transformed = opts.time_range.is_some()
        || opts.speed.map(|s| (s - 1.0).abs() > 0.01).unwrap_or(false)
        || opts.with_subway
        || opts.source_media.is_some();
    let resulting_subway = opts.with_subway || opts.has_existing_subway;

    let effective_uncensored = if opts.ym_uncensored && opts.source_media.is_none() {
        if let Some(tid) = crate::providers::yandex::extract_yandex_track_id(&opts.url) {
            crate::providers::fcensor::has_replacement(&tid).await
        } else {
            false
        }
    } else {
        false
    };

    // 1. Fast path: check file_id cache ONLY if clean original media with no source_media
    if !is_transformed
        && opts.source_media.is_none()
        && cache_fast_path::try_serve_from_cache(
            ctx,
            chat_id,
            reply_to,
            &opts,
            effective_uncensored,
        )
        .await?
    {
        return Ok(());
    }

    // 2. Slow path: acquire per-user lock with cancellation watch channel
    let (_user_guard, mut cancel_rx) = match ctx.queue.try_lock_user(user_id) {
        Some((guard, rx)) => (guard, rx),
        None => {
            let mut req = ctx.bot.send_message(
                chat_id,
                "У тебя уже выполняется одна операция. Дождись её завершения.",
            );
            if let Some(msg_id) = reply_to {
                req = req.reply_parameters(ReplyParameters::new(msg_id));
            }
            req.await?;
            return Ok(());
        }
    };

    let initial_status_text = if opts.with_subway {
        "⏳ Подготовка видео с Subway Surfers..."
    } else if opts.time_range.is_some() {
        "⏳ Нарезка клипа..."
    } else if opts.speed.is_some() {
        "⏳ Изменение скорости..."
    } else if opts.audio_only && opts.source_media.is_some() {
        "⏳ Извлечение аудио..."
    } else {
        "⏳ Подготовка к загрузке..."
    };

    let mut status_req = ctx
        .bot
        .send_message(chat_id, initial_status_text)
        .reply_markup(build_cancel_download_keyboard(user_id));
    if let Some(msg_id) = reply_to {
        status_req = status_req.reply_parameters(ReplyParameters::new(msg_id));
    }
    let status_msg = status_req.await?;

    let dl_progress = Arc::new(AtomicU8::new(0));
    let Some((media_result, temp_dir)) = acquire::acquire_media_for_pipeline(
        ctx,
        &opts,
        effective_uncensored,
        status_msg.id,
        chat_id,
        user_id,
        &dl_progress,
        &mut cancel_rx,
    )
    .await?
    else {
        return Ok(());
    };

    match media_result {
        Ok(MediaOutput::Audio(tracks)) => {
            sender::send_audio_tracks(
                ctx,
                chat_id,
                reply_to,
                user_id,
                status_msg.id,
                &opts,
                tracks,
                is_transformed,
                resulting_subway,
                effective_uncensored,
                &mut cancel_rx,
            )
            .await?;
        }
        Ok(MediaOutput::Video(video_file)) => {
            sender::send_video_file(
                ctx,
                chat_id,
                reply_to,
                user_id,
                status_msg.id,
                &opts,
                video_file,
                temp_dir.path(),
                &dl_progress,
                is_transformed,
                resulting_subway,
                &mut cancel_rx,
            )
            .await?;
        }
        Ok(MediaOutput::Photos(album)) => {
            sender::send_photo_album(
                ctx,
                chat_id,
                reply_to,
                user_id,
                status_msg.id,
                &opts,
                album,
                is_transformed,
                &mut cancel_rx,
            )
            .await?;
        }
        Err(err) => {
            ctx.bot
                .edit_message_text(chat_id, status_msg.id, format!("Ошибка: {err}"))
                .await?;
        }
    }

    Ok(())
}
